// A sound file's page on a phone (PhoneViewerKind.sound): nothing under its
// header and foot is there to see, so a tap never hides them and the
// status bar stays, unlike a picture's or a video's.
import 'package:factory_app/mobile/viewer_chrome.dart';
import 'package:factory_app/pane_chrome.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show workspace;
import 'harness.dart';

bool _shows(WidgetTester tester, Key key) => tester
    .widgetList<AnimatedOpacity>(
      find.ancestor(
        of: find.byKey(key),
        matching: find.byType(AnimatedOpacity),
      ),
    )
    .every((fade) => fade.opacity > 0);

Widget _page(PhoneViewerKind kind) => PhoneViewerScaffold(
  kind: kind,
  header: PhonePaneHeader(
    pane: PhonePane(title: 'standup.m4a', onBack: () {}),
  ),
  body: const Center(child: SizedBox(height: 96, child: Text('waveform'))),
  overlay: const SizedBox(height: 44, child: Text('Play')),
);

void main() {
  for (final (kind, hides) in const [
    (PhoneViewerKind.sound, false),
    (PhoneViewerKind.media, true),
  ]) {
    testWidgets(
      'a tap on ${kind.name}: the chrome '
      '${hides ? 'hides, the status bar with it' : 'stays, the status bar too'}',
      (tester) async {
        debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
        addTearDown(() => debugDefaultTargetPlatformOverride = null);
        final modes = <Object?>[];
        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          SystemChannels.platform,
          (call) async {
            if (call.method == 'SystemChrome.setEnabledSystemUIMode') {
              modes.add(call.arguments);
            }
            return null;
          },
        );
        addTearDown(
          () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
            SystemChannels.platform,
            null,
          ),
        );
        await Harness(workspace())
            .show(tester, size: const Size(393, 852), home: _page(kind));
        await pumpFrames(tester);
        expect(_shows(tester, viewerTopBar), isTrue);
        await tester.tapAt(const Offset(196, 600));
        await tester.pump(const Duration(milliseconds: 400));
        await pumpFrames(tester);
        expect(_shows(tester, viewerTopBar), !hides);
        expect(_shows(tester, viewerFootBar), !hides);
        expect(modes.contains('SystemUiMode.immersive'), hides);
      },
    );
  }
}
