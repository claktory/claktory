// The drawer's update row at the largest text goes to Settings → Version:
// the Version row in sight, wherever it sits in General's list.
import 'package:factory_app/mobile/platform_policy.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace() => Workspace(
  agents: [Agent(id: 'rivet', name: 'Rivet', modelAvailable: true)],
  selectedAgentId: 'rivet',
  settings: Settings(userName: 'Matt', name: 'mac-mini'),
  version: 'v0.1.10',
  latestRelease: 'v0.1.11',
  latestBackend: 'v0.1.11',
);

void main() {
  for (final platform in [TargetPlatform.iOS, TargetPlatform.android]) {
    testWidgets('${platform.name}: on a small phone at the largest text, the '
        "drawer's update row shows the Version row", (tester) async {
      debugDefaultTargetPlatformOverride = platform;
      PhonePlatformPolicy.debugAndroidPolicy =
          platform == TargetPlatform.android;
      addTearDown(() {
        debugDefaultTargetPlatformOverride = null;
        PhonePlatformPolicy.debugAndroidPolicy = false;
      });
      tester.platformDispatcher.textScaleFactorTestValue = 3.1;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final harness = Harness(_workspace())..appVersion = 'v0.1.10';
      await harness.show(tester, size: const Size(320, 568));
      await settle(tester);
      await tester.tap(find.bySemanticsLabel('Menu'));
      await pumpFrames(tester);
      await settle(tester);
      await tester.tap(find.text('Claktory v0.1.11 is ready'));
      await settle(tester);
      expect(harness.page.value, AppPage.settings);
      await pumpFrames(tester, const Duration(seconds: 1));
      expect(find.text('Check for updates').hitTestable(), findsOneWidget);
      expect(tester.takeException(), isNull);
    });
  }
}
