// An update offered, seen on a phone: the box pinned at the drawer's foot,
// under the thumb, however long the list; on an SE what Update leaves as it
// is folds to a caption line; it steps aside while the keyboard is up for
// the search; and at the largest text, or in a window too short for the box
// (a short Stage Manager window), one row under its top goes to
// Settings → Version; on an iPhone SE, a Pro Max and a 700×430 window. Each checks what it
// draws fits; with SHOTS set, drawn to PNGs there:
//   SHOTS=/tmp/update flutter test test/mobile_update_box_shots_test.dart
// test-bundle: alone (loads the app's fonts)
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:factory_app/mobile/drawer.dart' show drawerUpdateKey;
import 'package:factory_app/update.dart' show UpdateRowView;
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
    // Enough agents that the list runs past the screen.
    for (var i = 0; i < 24; i++)
      Agent(id: 'a$i', name: 'Agent $i', projectId: 'p1', modelAvailable: true),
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

  for (final (phone, size, scales) in const [
    ('se', Size(320, 568), [1.0, 3.1]),
    ('promax', Size(440, 956), [1.0, 3.1]),
    ('short', Size(700, 430), [1.0]),
  ]) {
    for (final scale in scales) {
      testWidgets('$phone at ${scale}x: the box pinned at the drawer\'s '
          'foot, whole, its buttons a finger tall', (tester) async {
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
        if (scale > 2 || phone == 'short') {
          // The largest sizes, or no room for the box: one row under the
          // drawer's top, whole.
          final row = find.text('Claktory v0.1.11 is ready');
          expect(row, findsOneWidget);
          expect(find.byKey(drawerUpdateKey), findsNothing);
          expect(tester.getRect(row).bottom, lessThan(size.height * 0.6));
          await _shot(tester, '$phone-$scale');
          await tester.tap(row);
          await settle(tester);
          expect(harness.page.value, AppPage.settings);
          await pumpFrames(tester, const Duration(seconds: 2));
          expect(find.text('Version'), findsOneWidget);
          return;
        }
        final box = find.byKey(drawerUpdateKey);
        expect(box, findsOneWidget);
        // At the foot, under the thumb, past a list longer than the screen.
        expect(tester.getRect(box).bottom, greaterThan(size.height - 40));
        expect(tester.getRect(box).bottom, lessThanOrEqualTo(size.height));
        expect(
          find.textContaining('Claktory v0.1.11 is ready', findRichText: true),
          findsOneWidget,
        );
        final update = find
            .ancestor(
              of: find.descendant(of: box, matching: find.text('Update')),
              matching: find.byType(Button),
            )
            .hitTestable();
        expect(update, findsOneWidget);
        expect(tester.getSize(update).height, greaterThanOrEqualTo(44));
        // This app, which Update leaves as it is: a caption line on an SE,
        // a row of its own on a Pro Max.
        const app =
            'Not changed by Update. Its new version comes from the App Store '
            'or TestFlight.';
        if (phone == 'se') {
          expect(
            find.descendant(of: box, matching: find.text('This app · $app')),
            findsOneWidget,
          );
          expect(
            find.descendant(of: box, matching: find.byType(UpdateRowView)),
            findsOneWidget,
          );
        } else {
          expect(
            find.descendant(of: box, matching: find.byType(UpdateRowView)),
            findsNWidgets(2),
          );
        }
        await _shot(tester, '$phone-$scale');
        // The keyboard up for the search: the box steps aside for the list.
        tester.view.viewInsets = FakeViewPadding(bottom: size.height * 0.4);
        addTearDown(tester.view.resetViewInsets);
        await pumpFrames(tester);
        expect(box, findsNothing);
        expect(tester.takeException(), isNull);
      });
    }
  }
}
