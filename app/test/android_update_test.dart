// The Android app offers Claktory's updates as every app does, but its own
// new version is a new APK from its link: Update never fetches or replaces
// the app.
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/mobile/platform_policy.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/update.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart' show Size;
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace({required String version, required String latest}) =>
    Workspace(
      agents: [Agent(id: 'rivet', name: 'Rivet', modelAvailable: true)],
      selectedAgentId: 'rivet',
      settings: Settings(userName: 'Matt', name: 'mac-mini'),
      version: version,
      latestRelease: latest,
      latestBackend: latest,
    );

/// The Android app: Android, with Android's own behavior.
void _android() {
  PhonePlatformPolicy.debugAndroidPolicy = true;
  addTearDown(() => PhonePlatformPolicy.debugAndroidPolicy = false);
}

Future<Harness> _show(
  WidgetTester tester,
  Workspace snapshot, {
  required String app,
}) async {
  final harness = Harness(snapshot)..appVersion = app;
  // A tablet's width, where a Mac shows the banner too.
  await harness.show(tester, size: const Size(1200, 900));
  await settle(tester);
  return harness;
}

void main() {
  testWidgets("the Android app offers the Claktory's update: Update updates "
      'only the Claktory, and its own new version comes from its download '
      'page', (tester) async {
    _android();
    final snapshot = _workspace(version: 'v0.1.11', latest: 'v0.1.12');
    final harness = await _show(tester, snapshot, app: 'v0.1.11');
    expect(updatesHere, isFalse);
    expect(updateOffered(snapshot, 'v0.1.11'), isTrue);
    expect(
      find.text(
        'Not changed by Update. Its new version comes from claktory.com/android.',
      ),
      findsWidgets,
    );
    await tester.tap(find.text('Update').first);
    await settle(tester);
    expect(harness.last.installUpdate.appPath, isEmpty);
    expect(harness.backend.fetched, isEmpty);
    expect(harness.quits, 0);
  });

  testWidgets("on an Android phone the drawer offers it, Update a finger's "
      'height', (tester) async {
    _android();
    final harness = Harness(_workspace(version: 'v0.1.11', latest: 'v0.1.12'))
      ..appVersion = 'v0.1.11';
    await harness.show(tester, size: const Size(412, 915));
    await settle(tester);
    await tester.tap(find.bySemanticsLabel('Menu'));
    await pumpFrames(tester);
    await settle(tester);
    final update = find.text('Update');
    expect(update, findsOneWidget);
    expect(find.textContaining('Claktory v0.1.12 is ready'), findsOneWidget);
    expect(
      find.text(
        'Not changed by Update. Its new version comes from claktory.com/android.',
      ),
      findsOneWidget,
    );
    final button = find.ancestor(of: update, matching: find.byType(Button));
    expect(tester.getSize(button.first).height, greaterThanOrEqualTo(48));
    await tester.tap(update);
    await settle(tester);
    expect(harness.last.installUpdate.appPath, isEmpty);
  });

  testWidgets('a Mac with the same release waiting shows it', (tester) async {
    final snapshot = _workspace(version: 'v0.1.11', latest: 'v0.1.12');
    await _show(tester, snapshot, app: 'v0.1.11');
    expect(updatesHere, isTrue);
    expect(find.text('Update'), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("on Android, a Claktory too old for the app has its own "
      "Update in the step, not an Update above that isn't there", (
    tester,
  ) async {
    _android();
    final harness = await _show(
      tester,
      _workspace(version: 'v0.1.11', latest: 'v0.2.0'),
      app: 'v0.2.0',
    );
    expect(find.text('Update Claktory on mac-mini'), findsWidgets);
    expect(find.textContaining('Update above'), findsNothing);
    final update = find.ancestor(
      of: find.text('Update Claktory on mac-mini'),
      matching: find.byType(Button),
    );
    await tester.ensureVisible(update);
    await pumpFrames(tester);
    await tester.tap(update);
    await pumpFrames(tester);
    expect(harness.last.installUpdate.appPath, isEmpty);
    expect(defaultTargetPlatform, TargetPlatform.android);
  });
}
