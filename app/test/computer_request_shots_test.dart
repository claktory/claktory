// An agent's computer requests, drawn as they look in its conversation on
// a Mac and on an iPhone, to check: adding a computer over ssh (through a
// jump host, after reading a web page), adding one without ssh, moving an
// agent to a computer that doesn't contain its commands, and approved.
// With SHOTS set, each is drawn to a PNG there:
//   SHOTS=/tmp/computer-request flutter test test/computer_request_shots_test.dart
// Without it, each still lays out without an overflow or an exception.
// test-bundle: alone (loads the app's fonts)
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'phone_sizes_test.dart' show loadGeist;

Future<void> _shot(WidgetTester tester, String name) async {
  expect(tester.takeException(), isNull, reason: name);
  final folder = Platform.environment['SHOTS'];
  if (folder == null) return;
  final boundary = tester.binding.renderViews.first;
  final layer = boundary.debugLayer! as OffsetLayer;
  final image = await tester.runAsync(
    () => layer.toImage(Offset.zero & boundary.size, pixelRatio: 2),
  );
  final bytes = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.png),
  );
  Directory(folder).createSync(recursive: true);
  File('$folder/$name.png').writeAsBytesSync(bytes!.buffer.asUint8List());
}

final _now = DateTime.now();

ComputerRequest _overSsh() => ComputerRequest(
  id: 'r1',
  kind: ComputerRequestKind.COMPUTER_REQUEST_KIND_ADD,
  askerId: 'june',
  warning:
      'June read a web page before asking. Check that build-box is your '
      'computer.',
  reason:
      'The test suite takes 40 minutes here. build-box has 32 cores and is '
      'idle most of the day.',
  name: 'build-box',
  overSsh: true,
  sshTarget: 'build-box',
  sshHost: 'build.example.com',
  sshUser: 'matt',
  sshPort: 22,
  sshProxy: 'jump.example.com',
  sshIdentities: ['/Users/matt/.ssh/id_ed25519', '/Users/matt/.ssh/id_rsa'],
  sshAgent: true,
  hostKeyType: 'ssh-ed25519',
  hostKeyFingerprint: 'SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s',
  hostKey: ComputerHostKey.COMPUTER_HOST_KEY_NEW,
  state: ComputerRequestState.COMPUTER_REQUEST_STATE_PENDING,
  digest: 'd-1',
  createdMs: Int64(_now.millisecondsSinceEpoch),
);

ComputerRequest _withoutSsh() => ComputerRequest(
  id: 'r2',
  kind: ComputerRequestKind.COMPUTER_REQUEST_KIND_ADD,
  askerId: 'june',
  reason: 'You said the Linux box under the desk is free.',
  name: 'desk-linux',
  state: ComputerRequestState.COMPUTER_REQUEST_STATE_PENDING,
  digest: 'd-2',
  createdMs: Int64(_now.millisecondsSinceEpoch),
);

ComputerRequest _place({bool approved = false}) => ComputerRequest(
  id: 'r3',
  kind: ComputerRequestKind.COMPUTER_REQUEST_KIND_PLACE,
  askerId: 'june',
  reason: 'The builds need Linux.',
  agentId: 'june',
  computerId: 'c1',
  computerName: 'build-box',
  computerHost: 'build.example.com',
  repositories: ['/Users/matt/code/factory', '/Users/matt/code/site'],
  secretNames: ['AWS', 'PIN'],
  uploads: true,
  state: approved
      ? ComputerRequestState.COMPUTER_REQUEST_STATE_APPROVED
      : ComputerRequestState.COMPUTER_REQUEST_STATE_PENDING,
  digest: 'd-3',
  createdMs: Int64(_now.millisecondsSinceEpoch),
  decidedMs: approved ? Int64(_now.millisecondsSinceEpoch) : Int64.ZERO,
);

void main() {
  setUpAll(loadGeist);
  setUp(() {
    // Dark, as Lucy checks them; no debug banner.
    final dispatcher = TestWidgetsFlutterBinding.instance.platformDispatcher;
    dispatcher.platformBrightnessTestValue = Brightness.dark;
    addTearDown(dispatcher.clearPlatformBrightnessTestValue);
    WidgetsApp.debugAllowBannerOverride = false;
    addTearDown(() => WidgetsApp.debugAllowBannerOverride = true);
  });

  for (final phone in [false, true]) {
    final where = phone ? 'iphone' : 'mac';
    for (final (scene, request) in [
      ('add-over-ssh', _overSsh()),
      ('add-without-ssh', _withoutSsh()),
      ('move', _place()),
      ('move-approved', _place(approved: true)),
    ]) {
      testWidgets('$scene on the $where', (tester) async {
        debugDefaultTargetPlatformOverride = phone
            ? TargetPlatform.iOS
            : TargetPlatform.macOS;
        addTearDown(() => debugDefaultTargetPlatformOverride = null);
        final harness = Harness(
          Workspace(
            agents: [
              Agent(
                id: 'june',
                name: 'June',
                color: 'green',
                modelAvailable: true,
              ),
            ],
            selectedAgentId: 'june',
            computers: [
              Computer(
                id: 'c1',
                name: 'build-box',
                state: ComputerState.COMPUTER_STATE_CONNECTED,
              ),
            ],
            remote: RemoteAccess(machine: 'Studio'),
          ),
        );
        harness.backend.transcript.load(
          Transcript(
            agentId: 'june',
            entries: [Entry(seq: Int64(12), computerRequest: request)],
          ),
        );
        await harness.show(
          tester,
          // Tall enough to show the whole card.
          size: phone ? const Size(393, 1400) : const Size(1100, 1200),
        );
        await pumpFrames(tester, const Duration(seconds: 1));
        await _shot(tester, '$where-$scene');
      });
    }
  }
}
