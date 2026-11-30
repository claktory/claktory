// Add a Claktory on an iPad that has one already: its quiet Join an
// organization opens the link's form in the same dialog, whole, its field
// and Continue in reach, at full width and in a Split View half at the
// largest text. With SHOTS set, PNGs of both:
//   SHOTS=/tmp/join flutter test test/ipad/add_claktory_join_test.dart
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/claktory_problem.dart' show showAddClaktory;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/sidebar.dart' show Sidebar;
import 'package:flutter/rendering.dart' show OffsetLayer;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import '../phone_sizes_test.dart' show loadGeist;
import 'as_ipad.dart';
import 'window_fixtures.dart' show TextFactor;

Future<void> _shot(WidgetTester tester, String name) async {
  final folder = Platform.environment['SHOTS'];
  if (folder == null) return;
  final boundary = tester.binding.renderViews.first;
  final layer = boundary.debugLayer! as OffsetLayer;
  final image = await tester.runAsync(
    () => layer.toImage(Offset.zero & boundary.size, pixelRatio: 1),
  );
  final bytes = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.png),
  );
  await tester.runAsync(
    () =>
        File('$folder/$name.png')
            .writeAsBytes(bytes!.buffer.asUint8List(), flush: true),
  );
}

void main() {
  for (final (name, size, text) in [
    ('13-landscape', const Size(1366, 1024), TextFactor.standard),
    ('11-portrait', const Size(834, 1194), TextFactor.standard),
    ('split-half-ax5', const Size(678, 1024), TextFactor.ax5),
  ]) {
    testWidgets("$name: Add a Claktory's Join an organization opens the "
        "link's form, whole, Continue in reach", (tester) async {
      asIPad();
      await tester.runAsync(loadGeist);
      tester.platformDispatcher.textScaleFactorTestValue = text;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final harness = Harness(
        Workspace(
          agents: [Agent(id: 'rivet', name: 'Rivet', modelAvailable: true)],
          selectedAgentId: 'rivet',
          settings: Settings(userName: 'Matt', name: 'Studio'),
        ),
      );
      await harness.show(tester, size: size);
      await pumpFrames(tester);
      showAddClaktory(tester.element(find.byType(Sidebar).first));
      await pumpFrames(tester);
      await _shot(tester, 'add-claktory-$name');
      expect(tester.takeException(), isNull);
      final join = find.text('Join an organization');
      await tester.ensureVisible(join.first);
      await pumpFrames(tester);
      expect(tester.getRect(join.first).bottom, lessThanOrEqualTo(size.height));
      await tester.tap(join.first);
      await pumpFrames(tester);
      await _shot(tester, 'add-claktory-join-$name');
      expect(tester.takeException(), isNull);
      expect(find.text('Paste the link your organization gave you.'), findsOne);
      final go = find.text('Continue');
      await tester.ensureVisible(go);
      await pumpFrames(tester);
      final at = tester.getRect(go);
      expect(at.bottom, lessThanOrEqualTo(size.height));
      expect(at.right, lessThanOrEqualTo(size.width));
      expect(
        find.text('Sign in with your email instead').hitTestable(),
        findsOneWidget,
      );
    });
  }
}
