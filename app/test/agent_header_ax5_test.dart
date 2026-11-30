// The agent's header at the largest text in a narrow window: everything in
// it fits, nothing cut through or overflowing, with or without a model, and
// its glyphs grow with the words beside them.
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show builder, workspace;
import 'harness.dart';

void main() {
  for (final platform in [TargetPlatform.windows, TargetPlatform.macOS]) {
    for (final scale in [2.25, 3.1]) {
      for (final model in [true, false]) {
        testWidgets('${platform.name} at ${scale}x, 600 px wide, '
            '${model ? 'with' : 'without'} a model: the header fits, its '
            'glyphs grown', (tester) async {
          debugDefaultTargetPlatformOverride = platform;
          addTearDown(() => debugDefaultTargetPlatformOverride = null);
          tester.platformDispatcher.textScaleFactorTestValue = scale;
          addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
          final harness = Harness(
            workspace(
              signedIn: model,
              agents: [builder(modelAvailable: model, working: false)],
            ),
          );
          harness.backend.transcript.load(Transcript(agentId: 'a1'));
          await harness.show(tester, size: const Size(600, 900));
          await settle(tester);
          expect(tester.takeException(), isNull);
          final more = find.bySemanticsLabel('More options for Builder');
          expect(tester.getRect(more).right, lessThanOrEqualTo(600));
          // Twice its size: as far as a glyph grows.
          expect(tester.getSize(more).width, 56);
          if (!model) {
            // The way on stays whole; why is under it, in the conversation.
            expect(find.text('Connect…'), findsOneWidget);
            expect(tester.getRect(find.text('Connect…')).right, lessThan(600));
          }
        });
      }
    }
  }

  testWidgets('wide enough, without a model it says so beside Connect…', (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.windows;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    tester.platformDispatcher.textScaleFactorTestValue = 2.25;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final harness = Harness(
      workspace(
        signedIn: false,
        agents: [builder(modelAvailable: false, working: false)],
      ),
    );
    harness.backend.transcript.load(Transcript(agentId: 'a1'));
    await harness.show(tester, size: const Size(1600, 900));
    await settle(tester);
    expect(tester.takeException(), isNull);
    expect(find.text('No model available'), findsOneWidget);
    expect(find.text('Connect…'), findsOneWidget);
  });
}
