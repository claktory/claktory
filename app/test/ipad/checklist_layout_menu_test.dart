// List or Board in the iPad's menu: listed with the Claktory's keys for
// it, enabled only while an expanded checklist shows its list or board,
// switching through the backend and named for the other layout.
import 'package:factory_app/ipad/commands.dart' show CommandMenu, menuKeysOf;
import 'package:factory_app/ipad/workbench.dart'
    show WorkbenchFocus, WorkbenchScope;
import 'package:factory_app/panes.dart' show togglePanel;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/shell.dart' show Shell;
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import 'as_ipad.dart';

const _channel = MethodChannel(CommandMenu.channelName);

/// The menu's List or Board as the system was last given it.
Map<Object?, Object?>? _item;

Workspace _workspace({List<Shortcut> shortcuts = const []}) => Workspace(
  projects: [Project(id: 'p1', name: 'Shop app', path: '/w/app')],
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      projectId: 'p1',
      modelAvailable: true,
      extensions: [AgentExtension(id: 'checklist', enabled: true)],
    ),
  ],
  extensions: [
    Extension(id: 'checklist', name: 'Checklist', icon: 'list-checks'),
  ],
  selectedAgentId: 'june',
  shortcuts: shortcuts,
);

Future<Harness> _show(WidgetTester tester, Workspace workspace) async {
  asIPad();
  _item = null;
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(_channel, (call) async {
    if (call.method != 'setCommands') return null;
    _item = ((call.arguments as Map)['commands'] as List)
        .cast<Map<Object?, Object?>>()
        .where((command) => command['id'] == 'checklist-layout')
        .firstOrNull;
    return true;
  });
  addTearDown(() => messenger.setMockMethodCallHandler(_channel, null));
  final focus = WorkbenchFocus();
  addTearDown(focus.dispose);
  final harness = Harness(workspace)..backend.appliesLayouts = true;
  harness.backend.extensionView.apply(
    ExtensionView(
      extensionId: 'checklist',
      agentId: 'june',
      title: 'Checklist',
      checklist: Checklist(
        items: [
          ChecklistItem(
            id: 1,
            text: 'Write the release notes',
            status: ChecklistStatus.CHECKLIST_STATUS_OPEN,
          ),
        ],
      ),
    ),
  );
  await harness.show(
    tester,
    size: const Size(1194, 834),
    home: WorkbenchScope(
      focus: focus,
      child: const Shell(rail: SizedBox(width: 56)),
    ),
  );
  await _frames(tester);
  return harness;
}

/// The menu hears of a change a frame after the workbench does, and it
/// publishes after the frame it rebuilds in.
Future<void> _frames(WidgetTester tester) async {
  await settle(tester);
  await tester.pump();
  await tester.pump();
}

Future<void> _menuRuns(WidgetTester tester, String id) async {
  await TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      .handlePlatformMessage(
        CommandMenu.channelName,
        const StandardMethodCodec().encodeMethodCall(
          MethodCall('run', {'id': id}),
        ),
        (_) {},
      );
  await _frames(tester);
}

void main() {
  testWidgets('only an expanded checklist enables it, and choosing it '
      'switches through the backend', (tester) async {
    final harness = await _show(tester, _workspace());
    expect(_item?['title'], 'Show Checklist as Board');
    expect(_item?['input'], 'b');
    expect(_item?['modifiers'], ['command']);
    expect(_item?['enabled'], isFalse);

    // Beside the conversation: still off.
    togglePanel(
      harness.backend,
      harness.backend.workspace.agent('june')!,
      'checklist',
    );
    await _frames(tester);
    expect(find.text('Write the release notes'), findsOneWidget);
    expect(_item?['enabled'], isFalse);

    await tester.tap(find.bySemanticsLabel('Expand Checklist').first);
    await _frames(tester);
    expect(_item?['enabled'], isTrue);

    await _menuRuns(tester, 'checklist-layout');
    final sent = harness.backend.sent.lastWhere(
      (message) => message.hasSetChecklistLayout(),
    );
    expect(sent.setChecklistLayout.board, isTrue);
    expect(_item?['title'], 'Show Checklist as List');

    await _menuRuns(tester, 'checklist-layout');
    expect(
      harness.backend.sent
          .lastWhere((message) => message.hasSetChecklistLayout())
          .setChecklistLayout
          .board,
      isFalse,
    );
    expect(_item?['title'], 'Show Checklist as Board');

    await tester.tap(find.bySemanticsLabel(RegExp('^Back to June')).first);
    await _frames(tester);
    expect(_item?['enabled'], isFalse);
  });

  testWidgets("the menu shows the Claktory's keys for it, as changed", (
    tester,
  ) async {
    await _show(
      tester,
      _workspace(
        shortcuts: [
          Shortcut(
            action: 'checklist_layout',
            bindings: [ShortcutBinding(keys: 'Primary+Shift+l')],
            changed: true,
          ),
        ],
      ),
    );
    expect(_item?['input'], 'l');
    expect(_item?['modifiers'], ['command', 'shift']);
  });

  test('a binding the menu can show is the first that applies here', () {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final keys = menuKeysOf([
      (keys: 'Primary+F5', platforms: const []),
      (keys: 'Control+b', platforms: const ['windows']),
      (keys: 'Alt+ArrowDown', platforms: const ['ipados']),
    ]);
    expect(keys?.trigger, LogicalKeyboardKey.arrowDown);
    expect(keys?.alt, isTrue);
    expect(keys?.meta, isFalse);
    expect(menuKeysOf([(keys: 'Home', platforms: const [])]), isNull);
    expect(
      menuKeysOf([(keys: 'Primary+Plus', platforms: const [])])?.trigger,
      isNotNull,
    );
  });
}
