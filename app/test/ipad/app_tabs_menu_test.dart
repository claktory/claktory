// An app view's Tabs in the iPad's menu: Next Tab and Previous Tab are
// listed while a view with Tabs shows, and step its tabs from the menu or
// the keys, one press one tab.
import 'dart:convert';

import 'package:factory_app/app_views/app_view.dart';
import 'package:factory_app/app_views/transport.dart';
import 'package:factory_app/ipad/commands.dart' show CommandMenu;
import 'package:factory_app/ipad/workbench.dart'
    show WorkbenchFocus, WorkbenchScope;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/shell.dart' show Shell;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../app_views_test.dart' show FakeAppViewTransport;
import '../harness.dart';
import 'as_ipad.dart';

const _channel = MethodChannel(CommandMenu.channelName);

/// What the system's menu was last given: each command's title and whether
/// it's enabled, in order.
final _menu = <String, (String, bool)>{};

const _titles = ['People', 'Claktories', 'Devices', 'Usage'];

FakeAppViewTransport _org() {
  final snapshot = jsonEncode({
    'version': '1.0',
    'createSurface': {
      'surfaceId': 'org-1',
      'catalogId': appViewCatalogV1,
      'components': [
        {
          'id': 'root',
          'component': 'Tabs',
          'tabs': [
            for (final (i, title) in _titles.indexed)
              {'title': title, 'child': 'page$i'},
          ],
        },
        for (final (i, title) in _titles.indexed)
          {'id': 'page$i', 'component': 'Text', 'text': '$title page'},
      ],
      'dataModel': <String, Object?>{},
    },
  });
  return FakeAppViewTransport()
    ..answer = (_) => AppSurfaceData(
      surfaceId: 'org-1',
      appId: 'org',
      title: 'Acme',
      state: AppViewState.open,
      snapshot: snapshot,
      seq: 0,
      error: '',
    );
}

/// The iPad's window, with the org app's view over it while [open].
Future<void> _show(WidgetTester tester, ValueNotifier<bool> open) async {
  asIPad();
  _menu.clear();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(_channel, (call) async {
    if (call.method != 'setCommands') return null;
    _menu.clear();
    for (final command in (call.arguments as Map)['commands'] as List) {
      final map = command as Map;
      _menu[map['id'] as String] = (
        map['title'] as String,
        map['enabled'] as bool,
      );
    }
    return true;
  });
  addTearDown(() => messenger.setMockMethodCallHandler(_channel, null));
  final focus = WorkbenchFocus();
  addTearDown(focus.dispose);
  final transport = _org();
  await Harness(
    Workspace(
      agents: [Agent(id: 'june', name: 'June')],
    ),
  ).show(
    tester,
    size: const Size(1194, 834),
    home: WorkbenchScope(
      focus: focus,
      child: Stack(
        children: [
          // Its own Overlay, so what the window lays over itself covers
          // only the window.
          Positioned.fill(
            child: Overlay(
              initialEntries: [
                OverlayEntry(
                  builder: (_) => const Shell(rail: SizedBox(width: 56)),
                ),
              ],
            ),
          ),
          Positioned.fill(
            child: ValueListenableBuilder(
              valueListenable: open,
              builder: (context, open, _) => open
                  ? AppView(transport: transport, appId: 'org', appName: 'Acme')
                  : const SizedBox.shrink(),
            ),
          ),
        ],
      ),
    ),
  );
  await settle(tester);
}

/// Tabs that came or went reach the menu a frame after the workbench hears
/// of them, and it publishes after the frame it rebuilds in.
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
  await settle(tester);
}

Future<void> _press(WidgetTester tester, LogicalKeyboardKey bracket) async {
  await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
  await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
  await tester.sendKeyEvent(bracket);
  await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
  await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
  await settle(tester);
}

void main() {
  testWidgets('Next Tab and Previous Tab are in the menu, off until a view '
      'with Tabs shows and off again once it goes', (tester) async {
    final open = ValueNotifier(false);
    addTearDown(open.dispose);
    await _show(tester, open);
    expect(_menu['next-tab'], ('Next Tab', false));
    expect(_menu['previous-tab'], ('Previous Tab', false));
    final order = _menu.keys.toList();

    open.value = true;
    await _frames(tester);
    expect(_menu['next-tab'], ('Next Tab', true));
    expect(_menu['previous-tab'], ('Previous Tab', true));
    expect(_menu.keys.toList(), order, reason: 'nothing shifts');

    open.value = false;
    await _frames(tester);
    expect(_menu['next-tab'], ('Next Tab', false));
    expect(_menu['previous-tab'], ('Previous Tab', false));
  });

  testWidgets("the menu's Next Tab and Previous Tab step the view's tabs, "
      'round the ends; a key press is one step, not two', (tester) async {
    final open = ValueNotifier(true);
    addTearDown(open.dispose);
    await _show(tester, open);
    expect(find.text('People page'), findsOneWidget);

    await _menuRuns(tester, 'next-tab');
    expect(find.text('Claktories page'), findsOneWidget);
    await _menuRuns(tester, 'previous-tab');
    await _menuRuns(tester, 'previous-tab');
    expect(find.text('Usage page'), findsOneWidget);

    // A device whose menu also fires for the press Flutter had: once.
    await _press(tester, LogicalKeyboardKey.bracketRight);
    expect(find.text('People page'), findsOneWidget);
    await _menuRuns(tester, 'next-tab');
    expect(find.text('People page'), findsOneWidget);
    await _press(tester, LogicalKeyboardKey.bracketLeft);
    expect(find.text('Usage page'), findsOneWidget);
  });
}
