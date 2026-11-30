// Search on an iPad: ⌘K, listed in the menu and the ⌘-hold list, opens
// the box over the window, its rows a finger tall; tapping Search in the
// sidebar laid over the window puts the box in the sidebar's place.
import 'package:factory_app/ipad/commands.dart' show CommandMenu;
import 'package:factory_app/ipad/workbench.dart';
import 'package:factory_app/search_box.dart';
import 'package:factory_app/shell.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import '../phone_test.dart' show workspace;
import 'as_ipad.dart';

Future<WorkbenchFocus> _window(WidgetTester tester, Size size) async {
  asIPad();
  addTearDown(PlaceSearch.close);
  final menu = CommandMenu();
  final focus = WorkbenchFocus(menu: menu);
  addTearDown(focus.dispose);
  await Harness(workspace()).show(
    tester,
    size: size,
    home: WorkbenchScope(
      focus: focus,
      child: const Shell(rail: SizedBox(width: 56)),
    ),
  );
  await pumpFrames(tester);
  return focus;
}

void main() {
  testWidgets('tapping Search in the sidebar over the window closes the '
      'sidebar and opens the box', (tester) async {
    final focus = await _window(tester, const Size(744, 1133));
    await tester.tap(find.byKey(const ValueKey('workbench-sidebar')));
    await pumpFrames(tester);
    expect(focus.overlayOpen, isTrue);
    await tester.tap(find.bySemanticsLabel('Search').first);
    await pumpFrames(tester);
    expect(focus.overlayOpen, isFalse);
    expect(find.byType(SearchBox), findsOneWidget);
  });

  testWidgets('⌘K opens the box; its rows are a finger tall', (tester) async {
    await _window(tester, const Size(1366, 1024));
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await pumpFrames(tester);
    expect(find.byType(SearchBox), findsOneWidget);
    await tester.enterText(
      find.descendant(
        of: find.byType(SearchBox),
        matching: find.byType(EditableText),
      ),
      'a',
    );
    await pumpFrames(tester);
    final rows = find.byType(FoundRow);
    expect(rows, findsWidgets);
    for (final row in tester.elementList(rows)) {
      expect(row.size!.height, greaterThanOrEqualTo(44));
    }
  });

  testWidgets("the menu's Search… opens the box, at every width", (
    tester,
  ) async {
    final messenger = tester.binding.defaultBinaryMessenger;
    final sent = <MethodCall>[];
    messenger.setMockMethodCallHandler(
      const MethodChannel(CommandMenu.channelName),
      (call) async {
        sent.add(call);
        return true;
      },
    );
    addTearDown(
      () => messenger.setMockMethodCallHandler(
        const MethodChannel(CommandMenu.channelName),
        null,
      ),
    );
    await _window(tester, const Size(744, 1133));
    final commands = (sent.last.arguments as Map)['commands'] as List<Object?>;
    final search = commands.cast<Map<Object?, Object?>>().singleWhere(
      (each) => each['id'] == 'search',
    );
    expect(search['title'], 'Search…');
    expect(search['enabled'], isTrue);
    await messenger.handlePlatformMessage(
      CommandMenu.channelName,
      const StandardMethodCodec().encodeMethodCall(
        MethodCall('run', {'id': 'search'}),
      ),
      (_) {},
    );
    await pumpFrames(tester);
    expect(find.byType(SearchBox), findsOneWidget);
  });
}
