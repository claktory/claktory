// The first-launch steps on a wide touch screen: a version step with its
// own Update has no banner offering it again over the step, and a step's
// card grows with the text, so a line in it isn't two words wide.
import 'package:factory_app/compatibility.dart';
import 'package:factory_app/name_step.dart' show StepCard;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/update.dart' show UpdateBanner;
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace() => Workspace(
  agents: [Agent(id: 'rivet', name: 'Rivet', modelAvailable: true)],
  selectedAgentId: 'rivet',
  settings: Settings(userName: 'Matt', name: 'Studio'),
  version: 'v0.1.31',
  latestRelease: 'v0.2.0',
  latestBackend: 'v0.2.0',
);

/// The card a step is drawn on.
final _card = find.descendant(
  of: find.byType(StepCard),
  matching: find.byWidgetPredicate(
    (widget) =>
        widget is Container &&
        widget.decoration is BoxDecoration &&
        (widget.decoration! as BoxDecoration).boxShadow != null,
  ),
);

Future<void> _iPad(
  WidgetTester tester, {
  required Size size,
  double scale = 1,
}) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  tester.platformDispatcher.textScaleFactorTestValue = scale;
  addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
  final harness = Harness(_workspace())..appVersion = 'v0.2.0';
  await harness.show(tester, size: size);
  await settle(tester);
}

void main() {
  testWidgets("an iPad's version step with its own Update has no banner "
      'over it', (tester) async {
    await _iPad(tester, size: const Size(1366, 1024));
    expect(find.byType(VersionStep), findsOneWidget);
    expect(find.byType(UpdateBanner).hitTestable(), findsNothing);
  });

  testWidgets("a Mac's version step keeps the banner its words point to", (
    tester,
  ) async {
    final harness = Harness(_workspace())..appVersion = 'v0.2.0';
    await harness.show(tester, size: const Size(1200, 800));
    await settle(tester);
    expect(find.text('Click Update above to update it.'), findsOneWidget);
    expect(find.byType(UpdateBanner).hitTestable(), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  for (final (scale, width, size) in [
    (1.0, 400.0, const Size(1200, 800)),
    (1.25, 500.0, const Size(1200, 800)),
    (2.0, 600.0, const Size(1200, 800)),
    (2.0, 620.0 - 2 * 16, const Size(620, 800)),
  ]) {
    testWidgets("a step's card grows with the text, half as wide again at "
        'most, and never past the window less its margins (${scale}x, '
        '${size.width.toInt()} wide)', (tester) async {
      tester.platformDispatcher.textScaleFactorTestValue = scale;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final harness = Harness(_workspace())..appVersion = 'v0.2.0';
      await harness.show(tester, size: size);
      await settle(tester);
      expect(tester.getSize(_card).width, width);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
  }
}
