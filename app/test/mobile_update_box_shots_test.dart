// An update offered, seen on a phone: the box under the drawer's name, and
// at the largest text one row under its top that goes to Settings →
// Version; on an iPhone SE and a Pro Max. Each checks
// what it draws fits; with SHOTS set, drawn to PNGs there:
//   SHOTS=/tmp/update flutter test test/mobile_update_box_shots_test.dart
// test-bundle: alone (loads the app's fonts)
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:factory_app/update.dart' show UpdateFootBox;
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'phone_sizes_test.dart' show loadGeist;

Workspace _workspace() => Workspace(
  projects: [Project(id: 'p1', name: 'Bakery', path: '/b')],
  agents: [
    Agent(id: 'rivet', name: 'Rivet', role: 'Admin', modelAvailable: true),
    Agent(
      id: 'june',
      name: 'June',
      role: 'Coordinator',
      projectId: 'p1',
      modelAvailable: true,
      status: AgentStatus.AGENT_STATUS_WORKING,
    ),
  ],
  selectedAgentId: 'june',
  settings: Settings(userName: 'Matt', name: 'mac-mini'),
  version: 'v0.1.10',
  latestRelease: 'v0.1.11',
  latestBackend: 'v0.1.11',
);

Future<void> _shot(WidgetTester tester, String name) async {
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

void main() {
  setUpAll(loadGeist);

  for (final (phone, size) in const [
    ('se', Size(320, 568)),
    ('promax', Size(440, 956)),
  ]) {
    for (final scale in const [1.0, 3.1]) {
      testWidgets('$phone at ${scale}x: the box under the drawer name, whole, '
          'its buttons a finger tall', (tester) async {
        debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
        addTearDown(() => debugDefaultTargetPlatformOverride = null);
        tester.platformDispatcher.textScaleFactorTestValue = scale;
        addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
        final harness = Harness(_workspace())..appVersion = 'v0.1.10';
        await harness.show(tester, size: size);
        await settle(tester);
        await tester.tap(find.bySemanticsLabel('Menu'));
        await pumpFrames(tester);
        await settle(tester);
        expect(tester.takeException(), isNull);
        if (scale > 2) {
          // The largest sizes: one row under the drawer's top, whole.
          final row = find.text('Claktory v0.1.11 is ready');
          expect(row, findsOneWidget);
          expect(find.byType(UpdateFootBox), findsNothing);
          expect(tester.getRect(row).bottom, lessThan(size.height * 0.6));
          await _shot(tester, '$phone-$scale');
          await tester.tap(row);
          await settle(tester);
          expect(harness.page.value, AppPage.settings);
          await pumpFrames(tester, const Duration(seconds: 2));
          expect(find.text('Version'), findsOneWidget);
          return;
        }
        final box = find.byType(UpdateFootBox);
        expect(box, findsOneWidget);
        // Under the drawer's name, in sight as it opens.
        expect(tester.getRect(box).top, lessThan(size.height / 2));
        expect(
          find.textContaining('Claktory v0.1.11 is ready', findRichText: true),
          findsOneWidget,
        );
        final update = find.ancestor(
          of: find.descendant(of: box, matching: find.text('Update')),
          matching: find.byType(Button),
        );
        expect(tester.getSize(update).height, greaterThanOrEqualTo(44));
        await _shot(tester, '$phone-$scale');
      });
    }
  }
}
