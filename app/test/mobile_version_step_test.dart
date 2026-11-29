// When this app and its Claktory can't work together, on a phone: the step
// names which side to update and has the button for it. Too old, the app:
// its store. Too new, Claktory: Update Claktory on mac-mini right in the
// step, which updates only Claktory, when mac-mini has a release this app
// works with; else the line to run there, and the step goes by itself.
import 'package:factory_app/app_source.dart';
import 'package:factory_app/command_card.dart' show CommandBlock;
import 'package:factory_app/compatibility.dart';
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace({required String version, String latest = ''}) =>
    Workspace(
      agents: [Agent(id: 'rivet', name: 'Rivet', modelAvailable: true)],
      selectedAgentId: 'rivet',
      settings: Settings(userName: 'Matt', name: 'mac-mini'),
      version: version,
      latestRelease: latest,
    );

Finder _button(String label) =>
    find.ancestor(of: find.text(label), matching: find.byType(Button));

Future<Harness> _show(
  WidgetTester tester,
  Workspace snapshot, {
  required String app,
  Size size = const Size(393, 852),
  double scale = 1,
}) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  tester.platformDispatcher.textScaleFactorTestValue = scale;
  addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
  final harness = Harness(snapshot)..appVersion = app;
  await harness.show(tester, size: size);
  await settle(tester);
  return harness;
}

void main() {
  testWidgets('this app too old: "Update this app", which side and why, '
      'and its store', (tester) async {
    debugAppSource = AppSource.testFlight;
    addTearDown(() => debugAppSource = null);
    final harness = await _show(
      tester,
      _workspace(version: 'v0.2.0'),
      app: 'v0.1.30',
    );
    expect(find.text('Update this app'), findsOneWidget);
    expect(
      find.text(
        "Claktory on mac-mini is v0.2.0, and this app (v0.1.30) can't work "
        'with it. Get the new app from TestFlight.',
      ),
      findsOneWidget,
    );
    await tester.tap(_button('TestFlight'));
    await pumpFrames(tester);
    expect(harness.opened, [testFlightUrl]);
    expect(harness.backend.sent.where((m) => m.hasInstallUpdate()), isEmpty);
  });

  for (final (size, scale) in [
    (const Size(393, 852), 1.0),
    (const Size(320, 568), 3.1),
  ]) {
    testWidgets('Claktory too old, with a release this app works with: '
        'Update Claktory on mac-mini in the step, which updates only '
        'Claktory (${size.width.toInt()} points, ${scale}x)', (tester) async {
      final harness = await _show(
        tester,
        _workspace(version: 'v0.1.31', latest: 'v0.2.0'),
        app: 'v0.2.0',
        size: size,
        scale: scale,
      );
      expect(find.byType(VersionStep), findsOneWidget);
      expect(find.text('Update Claktory on mac-mini'), findsWidgets);
      expect(
        find.text(
          'This app is v0.2.0, and Claktory on mac-mini is still v0.1.31.',
        ),
        findsOneWidget,
      );
      expect(find.byType(CommandBlock), findsNothing);
      final update = _button('Update Claktory on mac-mini');
      await tester.ensureVisible(update);
      await pumpFrames(tester);
      expect(tester.getSize(update).height, greaterThanOrEqualTo(44));
      expect(tester.takeException(), isNull);
      await tester.tap(update);
      await pumpFrames(tester);
      final sent = harness.backend.sent.where((m) => m.hasInstallUpdate());
      expect(sent, hasLength(1));
      // Only Claktory: a phone's app comes from its store.
      expect(sent.single.installUpdate.appPath, isEmpty);
    });
  }

  testWidgets('Claktory too old, with nothing to update to: the line to run '
      'on mac-mini, with Copy, and no button', (tester) async {
    final harness = await _show(
      tester,
      _workspace(version: 'v0.1.31', latest: 'v0.1.31'),
      app: 'v0.2.0',
    );
    expect(
      find.text(
        'This app is v0.2.0, and Claktory on mac-mini is still v0.1.31. On '
        'mac-mini, run this line to update it:',
      ),
      findsOneWidget,
    );
    expect(find.byType(CommandBlock), findsOneWidget);
    expect(
      find.text('This closes by itself once Claktory on mac-mini is updated.'),
      findsOneWidget,
    );
    expect(_button('Update Claktory on mac-mini'), findsNothing);
    expect(find.textContaining('Update above'), findsNothing);

    // Updated on mac-mini: the step goes by itself.
    harness.backend.workspace.apply(
      harness.backend.workspace.workspace.deepCopy()..version = 'v0.2.0',
    );
    await settle(tester);
    expect(find.byType(VersionStep), findsNothing);
  });
}
