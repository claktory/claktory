// Back from a result's page on a phone: the result you came from shows
// selected as the results slide in again, then lets go, as iOS Settings
// shows where you were.
import 'package:factory_app/mobile/platform_policy.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/settings_shell.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace() => Workspace(
  agents: [Agent(id: 'a1', name: 'Rivet', modelAvailable: true)],
  selectedAgentId: 'a1',
  settings: Settings(userName: 'Matt'),
  computers: [
    Computer(id: 'c1', name: 'Build box'),
    Computer(id: 'c2', name: 'Build farm'),
  ],
);

Finder get _search =>
    find.byWidgetPredicate((widget) => widget is SettingsSearchField);

bool _selected(WidgetTester tester, String label) => tester
    .widget<SettingsResultRow>(
      find.ancestor(
        of: find.text(label),
        matching: find.byType(SettingsResultRow),
      ),
    )
    .selected;

void main() {
  for (final android in [false, true]) {
    testWidgets('${android ? 'Android' : 'iPhone'}: Back shows the result '
        'you came from selected, then lets it go', (tester) async {
      debugDefaultTargetPlatformOverride = android
          ? TargetPlatform.android
          : TargetPlatform.iOS;
      PhonePlatformPolicy.debugAndroidPolicy = android;
      addTearDown(() {
        debugDefaultTargetPlatformOverride = null;
        PhonePlatformPolicy.debugAndroidPolicy = false;
      });
      final harness = Harness(_workspace());
      await harness.show(tester, size: const Size(390, 844));
      harness.page.value = AppPage.settings;
      await pumpFrames(tester);
      await tester.tap(_search);
      await tester.enterText(
        find.descendant(of: _search, matching: find.byType(EditableText)),
        'build',
      );
      await pumpFrames(tester);
      expect(_selected(tester, 'Build box'), isFalse);
      expect(_selected(tester, 'Build farm'), isFalse);

      await tester.tap(find.text('Build farm'));
      // Its page in, and its mark gone.
      await pumpFrames(tester);
      await tester.pump(const Duration(seconds: 3));
      await pumpFrames(tester);
      await tester.tap(find.bySemanticsLabel('Back').hitTestable().last);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 100));
      expect(_selected(tester, 'Build farm'), isTrue);
      expect(_selected(tester, 'Build box'), isFalse);

      // The results in place, then a moment.
      await tester.pump(const Duration(seconds: 1));
      await tester.pump(const Duration(seconds: 1));
      expect(_selected(tester, 'Build farm'), isFalse);
    });
  }
}
