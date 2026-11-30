// Esc on an iPad with a keyboard closes one thing at a time, the one on
// top first: a menu, then the sidebar over the window, then the expanded
// pane.
import 'dart:async';

import 'package:factory_app/scope.dart' show AppScope;
import 'package:factory_app/ipad/workbench.dart';
import 'package:factory_app/panes.dart';
import 'package:factory_app/shell.dart';
import 'package:factory_app/ipad/commands.dart' show CommandMenu;
import 'package:flutter/services.dart' show LogicalKeyboardKey, MethodChannel;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import '../panes_test.dart' show beside, glyphButton, snapshot, text;
import 'as_ipad.dart';

/// Whether the iPadOS menu was last sent Show Sidebar as one that can run.
bool? _sidebarEnabled;

Future<WorkbenchFocus> _expanded(WidgetTester tester, Size size) async {
  asIPad();
  _sidebarEnabled = null;
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const channel = MethodChannel(CommandMenu.channelName);
  messenger.setMockMethodCallHandler(channel, (call) async {
    if (call.method != 'setCommands') return null;
    for (final command in (call.arguments as Map)['commands'] as List) {
      final map = command as Map;
      if (map['id'] == 'sidebar') _sidebarEnabled = map['enabled'] as bool;
    }
    // Not taken: Flutter keeps the keys, as with no hardware menu.
    return false;
  });
  addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
  final focus = WorkbenchFocus();
  addTearDown(focus.dispose);
  final harness = Harness(snapshot(layout: beside()))
    ..backend.appliesLayouts = true;
  harness.backend.files['/w/main.rs'] = text('/w/main.rs', 'fn main() {}\n');
  await harness.show(
    tester,
    size: size,
    home: WorkbenchScope(
      focus: focus,
      child: const Shell(rail: SizedBox(width: 56)),
    ),
  );
  await settle(tester);
  if (glyphButton('Expand main.rs').evaluate().isEmpty) {
    await tester.tap(find.text('main.rs').first);
    await settle(tester);
  }
  await tester.tap(glyphButton('Expand main.rs'));
  await settle(tester);
  expect(find.byType(ExpandedPane), findsOneWidget);
  return focus;
}

Future<void> _esc(WidgetTester tester) async {
  await tester.sendKeyEvent(LogicalKeyboardKey.escape);
  await settle(tester);
}

void main() {
  for (final size in [const Size(1133, 744), const Size(744, 1133)]) {
    final name = '${size.width.round()}×${size.height.round()}';

    testWidgets('$name: with a pane expanded, Show Sidebar waits (the '
        'sidebar would open under the pane), so one Esc collapses it', (
      tester,
    ) async {
      final focus = await _expanded(tester, size);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyS);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      expect(focus.overlayOpen, isFalse);
      expect(_sidebarEnabled, isFalse);

      await _esc(tester);
      expect(find.byType(ExpandedPane), findsNothing);
      expect(_sidebarEnabled, isTrue);
    });

    testWidgets('$name: Esc closes a popover first, then collapses the '
        'expanded pane', (tester) async {
      final focus = await _expanded(tester, size);
      final back = find.textContaining('Back to ');
      final agent = AppScope.of(tester.element(back)).workspace.workspace.agents
          .firstWhere((a) => a.name == 'Builder');
      unawaited(showPanes(tester.element(back), agent: agent, focus: focus));
      await settle(tester);
      expect(find.byType(PanesList), findsOneWidget);

      await _esc(tester);
      expect(find.byType(PanesList), findsNothing);
      expect(find.byType(ExpandedPane), findsOneWidget);

      await _esc(tester);
      expect(find.byType(ExpandedPane), findsNothing);
    });
  }
}
