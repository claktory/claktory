// Back and Forward through every place the window shows, as in a browser:
// the mouse's side buttons and ⌘[ / ⌘] step through the agents picked in
// the sidebar, Settings and its sections, an app's view filling the window
// and focus mode, skipping what was deleted meanwhile.
import 'package:factory_app/agent_view.dart';
import 'package:factory_app/app_dock.dart' show openApp;
import 'package:factory_app/controls.dart' show showModal;
import 'package:factory_app/panes.dart' show ExpandedPane;
import 'package:factory_app/layout.dart' show chatKind, leaves;
import 'package:factory_app/needs_you_focus.dart'
    show focusModeOf, setFocusMode;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/settings_view.dart' show settingsShownOf;
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

final _charts = AppInfo(
  id: 'charts',
  name: 'Charts',
  icon: 'chart-column',
  state: AppState.APP_STATE_RUNNING,
  views: [AppViewSpec(id: 'main', title: 'Charts')],
);

Agent _agent(String id, String name) => Agent(
  id: id,
  name: name,
  modelAvailable: true,
  layout: ViewNode(
    id: 'chat',
    leaf: ViewLeaf(kind: chatKind),
  ),
);

/// Ana, Kai and Lea, Ana selected, with Charts; the backend selects what
/// the app asks it to, and lays out the panes asked for, as the real one
/// does.
Future<Harness> _show(WidgetTester tester) async {
  final harness = Harness(
    Workspace(
      agents: [_agent('a', 'Ana'), _agent('k', 'Kai'), _agent('l', 'Lea')],
      selectedAgentId: 'a',
      settings: Settings(userName: 'Matt'),
      apps: [_charts],
      appsAvailable: true,
      pinnedApps: ['charts'],
    ),
  )..backend.appliesLayouts = true;
  harness.backend.onSend = (message) {
    if (message.hasSelectAgent()) {
      harness.backend.workspace.apply(
        harness.backend.workspace.workspace.deepCopy()
          ..selectedAgentId = message.selectAgent.agentId,
      );
    }
  };
  await harness.show(tester, size: const Size(1400, 900));
  await settle(tester);
  return harness;
}

String _selected(Harness harness) =>
    harness.backend.workspace.workspace.selectedAgentId;

Future<void> _mouse(WidgetTester tester, int buttons) async {
  final press = await tester.startGesture(
    // The window's middle, whatever shows there.
    const Offset(900, 450),
    kind: PointerDeviceKind.mouse,
    buttons: buttons,
  );
  await press.up();
  await settle(tester);
}

Future<void> _back(WidgetTester tester) => _mouse(tester, kBackMouseButton);
Future<void> _forward(WidgetTester tester) =>
    _mouse(tester, kForwardMouseButton);

Future<void> _pick(WidgetTester tester, String name) async {
  await tester.tap(find.text(name).first);
  await settle(tester);
}

bool _settingsBeside(Harness harness) =>
    leaves(harness.backend.workspace.agent(_selected(harness))!.layout)
        .any((leaf) => leaf.leaf.kind == 'settings');

void main() {
  testWidgets('a pick in the sidebar adds to the history: Back and Forward '
      'step through the agents picked, by the keys and the mouse', (
    tester,
  ) async {
    final harness = await _show(tester);
    await _pick(tester, 'Kai');
    await _pick(tester, 'Lea');
    expect(_selected(harness), 'l');

    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.bracketLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await settle(tester);
    expect(_selected(harness), 'k');
    await _back(tester);
    expect(_selected(harness), 'a');
    await _back(tester);
    expect(_selected(harness), 'a', reason: 'nothing before it');

    await _forward(tester);
    expect(_selected(harness), 'k');
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.bracketRight);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await settle(tester);
    expect(_selected(harness), 'l');

    // A new pick after going back drops what was ahead.
    await _back(tester);
    await _pick(tester, 'Ana');
    await _forward(tester);
    expect(_selected(harness), 'a');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("before the workspace arrives there's nowhere to go back "
      'to: Back past the first agent does nothing, and Forward still goes '
      'to the next', (tester) async {
    final harness = Harness(
      Workspace(
        agents: [_agent('a', 'Ana'), _agent('k', 'Kai'), _agent('l', 'Lea')],
        selectedAgentId: 'a',
        settings: Settings(userName: 'Matt'),
      ),
    )..backend.appliesLayouts = true;
    final snapshot = harness.backend.workspace.workspace;
    harness.backend.workspace.clear();
    harness.backend.onSend = (message) {
      if (message.hasSelectAgent()) {
        harness.backend.workspace.apply(
          harness.backend.workspace.workspace.deepCopy()
            ..selectedAgentId = message.selectAgent.agentId,
        );
      }
    };
    await harness.show(tester, size: const Size(1400, 900));
    await settle(tester);
    harness.backend.workspace.apply(snapshot);
    await settle(tester);
    await _pick(tester, 'Kai');
    await _pick(tester, 'Lea');

    await _back(tester);
    await _back(tester);
    expect(_selected(harness), 'a');
    await _back(tester);
    expect(_selected(harness), 'a', reason: 'nothing before it');
    await _forward(tester);
    expect(_selected(harness), 'k');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('Settings beside the conversation, then one of its sections: '
      'Back goes to the section before, then closes Settings; Forward opens '
      'it again', (tester) async {
    final harness = await _show(tester);
    await tester.tap(find.bySemanticsLabel('Settings'));
    await settle(tester);
    expect(_settingsBeside(harness), isTrue);
    await tester.tap(find.text('Display').first);
    await settle(tester);
    final shown = settingsShownOf(harness.backend);
    expect(shown.value, 'display');

    await _back(tester);
    expect(shown.value, 'profile');
    expect(find.text('Your name'), findsWidgets);
    expect(_settingsBeside(harness), isTrue);
    await _back(tester);
    expect(_settingsBeside(harness), isFalse);

    await _forward(tester);
    expect(_settingsBeside(harness), isTrue);
    await _forward(tester);
    expect(shown.value, 'display');
  });

  testWidgets("an app's view filling the window: the mouse's Back closes it "
      'and Forward opens it again', (tester) async {
    await _show(tester);
    openApp(tester.element(find.byType(AgentView)), _charts);
    await settle(tester);
    await tester.pump(const Duration(seconds: 1));
    expect(find.byType(ExpandedPane), findsOneWidget);

    final over = await tester.startGesture(
      tester.getCenter(find.byType(ExpandedPane)),
      kind: PointerDeviceKind.mouse,
      buttons: kBackMouseButton,
    );
    await over.up();
    await settle(tester);
    expect(find.byType(ExpandedPane), findsNothing);

    await _forward(tester);
    await tester.pump(const Duration(seconds: 1));
    expect(find.byType(ExpandedPane), findsOneWidget);
  });

  testWidgets('focus mode is a place too: Back leaves it', (tester) async {
    final harness = await _show(tester);
    setFocusMode(harness.backend, true);
    await settle(tester);
    await _mouse(tester, kBackMouseButton);
    expect(focusModeOf(harness.backend).value, isFalse);
  });

  testWidgets('an agent deleted meanwhile is skipped', (tester) async {
    final harness = await _show(tester);
    await _pick(tester, 'Kai');
    await _pick(tester, 'Lea');
    harness.backend.workspace.apply(
      harness.backend.workspace.workspace.deepCopy()
        ..agents.removeWhere((agent) => agent.id == 'k'),
    );
    await settle(tester);
    await _back(tester);
    expect(_selected(harness), 'a');
  });

  testWidgets('with a dialog open over the window, Back leaves the window '
      'as it is', (tester) async {
    final harness = await _show(tester);
    await _pick(tester, 'Kai');
    showModal(
      tester.element(find.byType(AgentView)),
      (context, close) => const SizedBox(width: 200, height: 100),
    );
    await settle(tester);
    await _back(tester);
    expect(_selected(harness), 'k');
  });

  testWidgets("the history is only the window's: nothing is sent for it but "
      'what showing a place asks', (tester) async {
    final harness = await _show(tester);
    await _pick(tester, 'Kai');
    harness.backend.sent.clear();
    await _back(tester);
    expect(
      [for (final message in harness.backend.sent) message.whichBody()],
      [ClientMessage_Body.selectAgent],
    );
  });
}
