// Shortcuts: the Claktory's bindings for Back and Forward, matched against
// keys and mouse buttons as each system names them, and Settings →
// Shortcuts, which turns Claktory's own off and on, records the person's,
// removes them and restores the defaults, all through the backend.
import 'package:factory_app/agent_view.dart';
import 'package:factory_app/controls.dart' show Toggle;
import 'package:factory_app/layout.dart' show chatKind, leaves;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/shortcuts.dart';
import 'package:factory_app/shortcuts_settings.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart' show EditableText, Focus;
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

ShortcutBinding _b(String keys, [List<String> platforms = const []]) =>
    ShortcutBinding(keys: keys, platforms: platforms);

/// Back and Forward as a backend with shortcuts says them; Back's
/// [back] when the person changed it.
List<Shortcut> _shortcuts({List<ShortcutBinding>? back}) {
  final backDefaults = [
    _b('MouseBack'),
    _b('Primary+['),
    _b('Alt+ArrowLeft', ['windows', 'linux']),
  ];
  return [
    Shortcut(
      action: 'back',
      bindings: back ?? backDefaults,
      defaults: backDefaults,
      changed: back != null,
    ),
    Shortcut(
      action: 'forward',
      bindings: [
        _b('MouseForward'),
        _b('Primary+]'),
        _b('Alt+ArrowRight', ['windows', 'linux']),
      ],
      defaults: [
        _b('MouseForward'),
        _b('Primary+]'),
        _b('Alt+ArrowRight', ['windows', 'linux']),
      ],
    ),
  ];
}

Agent _agent(String id, String name) =>
    Agent(id: id, name: name, modelAvailable: true);

Future<Harness> _show(
  WidgetTester tester, {
  List<ShortcutBinding>? back,
}) async {
  final harness = Harness(
    Workspace(
      agents: [_agent('a', 'Ana'), _agent('k', 'Kai')],
      selectedAgentId: 'a',
      settings: Settings(userName: 'Matt'),
      shortcuts: _shortcuts(back: back),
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

Future<void> _chord(
  WidgetTester tester,
  List<LogicalKeyboardKey> held,
  LogicalKeyboardKey key,
) async {
  for (final modifier in held) {
    await tester.sendKeyDownEvent(modifier);
  }
  await tester.sendKeyEvent(key);
  for (final modifier in held.reversed) {
    await tester.sendKeyUpEvent(modifier);
  }
  await settle(tester);
}

List<SetShortcut> _sets(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasSetShortcut()) message.setShortcut,
];

Future<void> _openShortcuts(WidgetTester tester, Harness harness) async {
  harness.page.value = AppPage.settings;
  await settle(tester);
  harness.backend.settingsSection.value = 'shortcuts';
  await settle(tester);
}

void main() {
  group('keys as a system names them', () {
    tearDown(() => debugDefaultTargetPlatformOverride = null);

    test('Primary is ⌘ on a Mac and Ctrl on Windows, in labels too', () {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      expect(keysLabel('Primary+['), '⌘[');
      expect(keysLabel('Primary+Shift+b'), '⇧⌘B');
      expect(keysLabel('Alt+ArrowLeft'), '⌥←');
      expect(keysLabel('MouseBack'), 'Mouse Back button');
      debugDefaultTargetPlatformOverride = TargetPlatform.windows;
      expect(keysLabel('Primary+['), 'Ctrl+[');
      expect(keysLabel('Primary+Shift+b'), 'Ctrl+Shift+B');
      expect(keysLabel('Meta+Plus'), 'Win++');
    });

    test('a binding for some systems applies only on them', () {
      const alt = (keys: 'Alt+ArrowLeft', platforms: ['windows', 'linux']);
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      expect(appliesHere(alt), isFalse);
      debugDefaultTargetPlatformOverride = TargetPlatform.linux;
      expect(appliesHere(alt), isTrue);
      expect(platformsLabel(alt), 'Windows and Linux');
    });
  });

  testWidgets("the Claktory's bindings are the ones that work: Back moved "
      'to F6, ⌘[ and the mouse button no longer go back', (tester) async {
    final harness = await _show(tester, back: [_b('F6')]);
    await tester.tap(find.text('Kai').first);
    await settle(tester);
    expect(_selected(harness), 'k');

    await _chord(tester, [
      LogicalKeyboardKey.metaLeft,
    ], LogicalKeyboardKey.bracketLeft);
    final press = await tester.startGesture(
      tester.getCenter(find.byType(AgentView)),
      kind: PointerDeviceKind.mouse,
      buttons: kBackMouseButton,
    );
    await press.up();
    await settle(tester);
    expect(_selected(harness), 'k');

    await _chord(tester, [], LogicalKeyboardKey.f6);
    expect(_selected(harness), 'a');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('Settings → Shortcuts: a switch turns one of Claktory\'s off, '
      'Record key… adds the keys pressed, Remove takes them away, Restore '
      'defaults puts them back', (tester) async {
    final harness = await _show(
      tester,
      back: [_b('MouseBack'), _b('Primary+Shift+b')],
    );
    await _openShortcuts(tester, harness);
    expect(find.byType(ShortcutSettings), findsOneWidget);
    expect(find.text('⌘['), findsOneWidget, reason: 'off, still listed');
    expect(find.text('⇧⌘B'), findsOneWidget);
    expect(find.text('⌥←'), findsOneWidget);
    expect(find.text('On Windows and Linux only'), findsWidgets);

    // ⌘[ turned on again: it goes back where it was, after the mouse.
    final toggles = tester.widgetList<Toggle>(find.byType(Toggle)).toList();
    final primary = toggles.firstWhere((t) => t.label == 'Back: ⌘[');
    expect(primary.value, isFalse);
    primary.onChanged!(true);
    await settle(tester);
    expect(_sets(harness).last.action, 'back');
    expect(
      [for (final b in _sets(harness).last.bindings) b.keys],
      ['MouseBack', 'Primary+[', 'Primary+Shift+b'],
    );

    await tester.tap(find.text('Remove').first);
    await settle(tester);
    expect(
      [for (final b in _sets(harness).last.bindings) b.keys],
      ['MouseBack'],
    );

    await tester.tap(find.text('Record key…').first);
    await settle(tester);
    expect(find.textContaining('Press the keys for Back'), findsOneWidget);
    await _chord(tester, [
      LogicalKeyboardKey.metaLeft,
      LogicalKeyboardKey.altLeft,
    ], LogicalKeyboardKey.keyK);
    expect(
      [for (final b in _sets(harness).last.bindings) b.keys],
      ['MouseBack', 'Primary+Shift+b', 'Primary+Alt+k'],
    );
    expect(find.textContaining('Press the keys for Back'), findsNothing);

    await tester.tap(find.text('Restore defaults'));
    await settle(tester);
    expect(_sets(harness).last.reset, isTrue);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('a refusal says why under the action, as the backend words it', (
    tester,
  ) async {
    final harness = await _show(tester);
    await _openShortcuts(tester, harness);
    expect(find.text('Restore defaults'), findsNothing, reason: 'at defaults');
    harness.backend.refuse =
        'Primary+[ already goes Back by default, so it '
        "can't go Forward too.";
    await tester.tap(find.text('Record key…').at(1));
    await settle(tester);
    await _chord(tester, [
      LogicalKeyboardKey.metaLeft,
    ], LogicalKeyboardKey.bracketLeft);
    expect(
      find.text("⌘[ already goes Back by default, so it can't go Forward too."),
      findsOneWidget,
      reason: 'the keys as the rows show them, with nothing to ask Rivet',
    );
    expect(find.textContaining('Ask Rivet'), findsNothing);
    expect(_sets(harness).last.action, 'forward');

    harness.backend.refuse =
        '"Primary+Control+b" can\'t have Primary and Control together: '
        'Primary is Ctrl on Windows and Linux.';
    await tester.tap(find.text('Record key…').at(1));
    await settle(tester);
    expect(
      find.textContaining('already goes Back'),
      findsNothing,
      reason: 'a new recording starts clear',
    );
    await _chord(tester, [
      LogicalKeyboardKey.controlLeft,
      LogicalKeyboardKey.metaLeft,
    ], LogicalKeyboardKey.keyB);
    expect(
      find.text(
        "⌃⌘B can't have ⌘ and ⌃ together: ⌘ is Ctrl on Windows and Linux.",
      ),
      findsOneWidget,
    );
    await tester.tap(find.text('Record key…').at(1));
    await settle(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.textContaining('together'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('recording takes the keys even while something around it had '
      "them, as an iPad's expanded Settings does", (tester) async {
    final harness = await _show(tester);
    await _openShortcuts(tester, harness);
    // Something around it holds the keys, as an expanded pane does.
    final around = Focus.of(tester.element(find.byType(ShortcutSettings)))
      ..requestFocus();
    await settle(tester);
    await tester.tap(find.text('Record key…').first);
    await settle(tester);
    await _chord(tester, [
      LogicalKeyboardKey.metaLeft,
      LogicalKeyboardKey.shiftLeft,
    ], LogicalKeyboardKey.keyJ);
    expect(find.textContaining('Press the keys'), findsNothing);
    expect([
      for (final b in _sets(harness).last.bindings) b.keys,
    ], contains('Primary+Shift+j'));
    // Recorded, the keys go back to what had them (Esc leaves the pane).
    expect(around.hasFocus, isTrue);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("on a Mac, from Settings beside the conversation while the "
      'message box has the keys: recording takes every chord, ⌘] included, '
      'and Esc cancels only the recording', (tester) async {
    final harness = Harness(
      Workspace(
        agents: [
          for (final (id, name) in [('a', 'Ana'), ('k', 'Kai')])
            Agent(
              id: id,
              name: name,
              modelAvailable: true,
              layout: ViewNode(
                id: 'chat',
                leaf: ViewLeaf(kind: chatKind),
              ),
            ),
        ],
        selectedAgentId: 'a',
        settings: Settings(userName: 'Matt'),
        shortcuts: _shortcuts(),
      ),
    )..backend.appliesLayouts = true;
    await harness.show(tester, size: const Size(1400, 900));
    await settle(tester);
    await tester.tap(find.bySemanticsLabel('Settings'));
    await settle(tester);
    await tester.tap(find.text('Shortcuts').first);
    await settle(tester);
    expect(find.byType(ShortcutSettings), findsOneWidget);
    expect(
      leaves(harness.backend.workspace.agent('a')!.layout)
          .any((leaf) => leaf.leaf.kind == 'settings'),
      isTrue,
      reason: 'Settings beside the conversation',
    );
    Future<void> record() async {
      await tester.tap(
        find.byType(EditableText).first,
        kind: PointerDeviceKind.mouse,
      );
      await settle(tester);
      await tester.tap(
        find.text('Record key…').first,
        kind: PointerDeviceKind.mouse,
      );
      await settle(tester);
      expect(find.textContaining('Press the keys'), findsOneWidget);
    }

    await record();
    await _chord(tester, [
      LogicalKeyboardKey.controlLeft,
      LogicalKeyboardKey.metaLeft,
    ], LogicalKeyboardKey.keyB);
    expect(_sets(harness).last.bindings.last.keys, 'Primary+Control+b');

    await record();
    await _chord(tester, [
      LogicalKeyboardKey.metaLeft,
    ], LogicalKeyboardKey.bracketRight);
    expect(_sets(harness).last.bindings.last.keys, 'Primary+]');
    expect(_selected(harness), 'a', reason: 'recorded, not gone Forward');
    expect(find.byType(ShortcutSettings), findsOneWidget);

    final sent = _sets(harness).length;
    await record();
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.textContaining('Press the keys'), findsNothing);
    expect(find.byType(ShortcutSettings), findsOneWidget, reason: 'still open');
    expect(_sets(harness), hasLength(sent));
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('Esc cancels recording, sending nothing', (tester) async {
    final harness = await _show(tester);
    await _openShortcuts(tester, harness);
    await tester.tap(find.text('Record key…').first);
    await settle(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.textContaining('Press the keys'), findsNothing);
    expect(_sets(harness), isEmpty);
    expect(find.byType(ShortcutSettings), findsOneWidget, reason: 'still open');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("a Claktory from before shortcuts shows no Shortcuts, and its "
      'window keeps the defaults', (tester) async {
    final harness = Harness(
      Workspace(
        agents: [_agent('a', 'Ana')],
        selectedAgentId: 'a',
        settings: Settings(userName: 'Matt'),
      ),
    );
    await harness.show(tester, size: const Size(1400, 900));
    await _openShortcuts(tester, harness);
    expect(find.byType(ShortcutSettings), findsNothing);
    expect(
      bindingsIn(harness.backend.workspace.workspace, ShortcutAction.back),
      defaultBindings[ShortcutAction.back],
    );
  });
}
