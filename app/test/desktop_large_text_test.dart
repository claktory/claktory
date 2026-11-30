// A computer's window at the largest text sizes (Windows' 225%, a Mac's
// 200%): the sidebar's list keeps room, its foot (agents at work, Settings,
// More, an update, the connection) taking at most half and scrolling past
// that, and buttons grow with their words rather than cut them.
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _window = Size(1195, 640);

Workspace _workspace() => Workspace(
  projects: [Project(id: 'p1', name: 'Factory')],
  agents: [
    Agent(id: 'rivet', name: 'Rivet', role: 'Admin', modelAvailable: true),
    Agent(id: 'kai', name: 'Kai', projectId: 'p1', modelAvailable: true),
  ],
  chats: [Chat(id: 'c1', title: 'Old chat')],
  selectedAgentId: 'kai',
);

/// Whether [text] is drawn whole: as tall as its lines, inside its button.
void _whole(WidgetTester tester, String text) {
  final found = find.text(text).first;
  final paragraph = tester.renderObject<RenderParagraph>(found);
  expect(
    paragraph.size.height,
    greaterThanOrEqualTo(
      paragraph.getMinIntrinsicHeight(paragraph.size.width) - 0.5,
    ),
    reason: '"$text" is cut',
  );
  final button = find.ancestor(of: found, matching: find.byType(Button));
  final inside = tester.getRect(button.first).inflate(0.5);
  final rect = tester.getRect(found);
  expect(
    inside.contains(rect.topLeft) && inside.contains(rect.bottomRight),
    isTrue,
    reason: '"$text" runs past its button',
  );
}

void main() {
  for (final (platform, scale) in [
    (TargetPlatform.windows, 2.25),
    (TargetPlatform.macOS, 2.0),
  ]) {
    group('on ${platform.name} at ${scale}x text', () {
      void on(WidgetTester tester) {
        debugDefaultTargetPlatformOverride = platform;
        addTearDown(() => debugDefaultTargetPlatformOverride = null);
        tester.platformDispatcher.textScaleFactorTestValue = scale;
        addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      }

      testWidgets("the sidebar's foot leaves its list room, and its rows "
          'take their clicks', (tester) async {
        on(tester);
        final harness = Harness(_workspace());
        await harness.show(tester, size: _window);
        await settle(tester);
        expect(tester.takeException(), isNull);
        final foot = find.ancestor(
          of: find.text('More'),
          matching: find.byType(SingleChildScrollView),
        );
        final footTop = tester.getRect(foot.first).top;
        expect(
          footTop,
          greaterThanOrEqualTo(_window.height / 2 - 1),
          reason: 'the foot takes at most half',
        );
        for (final row in ['Needs you', 'Rivet']) {
          final rect = tester.getRect(find.text(row).first);
          expect(rect.bottom, lessThanOrEqualTo(footTop), reason: row);
          // What's under the pointer there is the row, not the foot.
          final hit = HitTestResult();
          tester.binding.hitTestInView(hit, rect.center, tester.view.viewId);
          expect(
            hit.path.any(
              (entry) =>
                  entry.target == tester.renderObject(find.text(row).first),
            ),
            isTrue,
            reason: '$row takes its click',
          );
        }
        // Scrolled, the foot shows the rest of itself.
        await tester.drag(foot.first, const Offset(0, -1000));
        await settle(tester);
        expect(tester.takeException(), isNull);
        expect(harness.page.value, isNot(AppPage.settings));
      });

      testWidgets("Settings' Done and Profile's Shuffle colors show whole", (
        tester,
      ) async {
        on(tester);
        final harness = Harness(_workspace());
        await harness.show(tester, size: _window);
        await settle(tester);
        harness.page.value = AppPage.settings;
        await pumpFrames(tester);
        await settle(tester);
        expect(tester.takeException(), isNull);
        _whole(tester, 'Done');
        if (find.text('Shuffle colors').evaluate().isEmpty) {
          await tester.tap(find.text('Profile').first);
          await settle(tester);
        }
        _whole(tester, 'Shuffle colors');
      });
    });
  }

  testWidgets('at ordinary sizes a button stays 28 high', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.windows;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace());
    await harness.show(tester, size: _window);
    await settle(tester);
    harness.page.value = AppPage.settings;
    await pumpFrames(tester);
    await settle(tester);
    expect(tester.getSize(find.widgetWithText(Button, 'Done')).height, 28);
  });
}
