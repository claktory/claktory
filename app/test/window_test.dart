import 'package:factory_app/controls.dart';
import 'package:factory_app/identity.dart';
import 'package:factory_app/sidebar.dart' show Sidebar;
import 'package:factory_app/scope.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'focus_test.dart' show focusedOn;
import 'harness.dart';

void main() {
  /// What the app asked of the native window.
  late List<String> calls;

  setUp(() {
    calls = [];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(const MethodChannel('factory/window'), (
          call,
        ) async {
          // Whether the window takes dropped files isn't moving it.
          if (call.method != 'takeFiles') calls.add(call.method);
          return null;
        });
  });

  Future<Harness> showFocused(WidgetTester tester) async {
    final harness = Harness(focusedOn('p1'));
    await harness.show(tester);
    await settle(tester);
    return harness;
  }

  testWidgets('header bars sit at the top of the window', (tester) async {
    final harness = await showFocused(tester);
    // The sidebar's band and the agent's header.
    final bands = find.byType(WindowDrag);
    expect(bands, findsNWidgets(2));
    for (var i = 0; i < 2; i++) {
      expect(tester.getTopLeft(bands.at(i)).dy, 0);
    }
    expect(tester.getTopLeft(find.text('Builder').last).dy, lessThan(44));

    await harness.apply(tester, focusedOn(''));
    for (final page in [AppPage.settings, AppPage.marketplace]) {
      harness.page.value = page;
      await settle(tester);
      expect(
        tester.getTopLeft(find.text('Done')).dy,
        lessThan(titleBarHeight),
        reason: '$page starts with its header',
      );
    }
  });

  testWidgets('an update waits in the sidebar\'s foot, beside the version, '
      'and the header keeps the top', (tester) async {
    final harness = Harness(
      focusedOn('p1', version: '2026.11.18-1600', latest: '2026.11.18-1700'),
    );
    await harness.show(tester);
    await settle(tester);
    expect(find.text('Claktory 2026.11.18-1700 is ready.'), findsNothing);
    final box = tester.getRect(find.byKey(const ValueKey('update-foot-box')));
    final sidebar = tester.getRect(find.byType(Sidebar));
    expect(box.left, greaterThanOrEqualTo(sidebar.left));
    expect(box.right, lessThanOrEqualTo(sidebar.right));
    expect(box.top, greaterThan(sidebar.center.dy));
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('update-foot-box')),
        matching: find.textContaining('Claktory 2026.11.18-1700 is ready'),
      ),
      findsOneWidget,
    );
    expect(
      tester.getTopLeft(find.text('Builder').last).dy,
      lessThan(titleBarHeight),
    );
  });

  testWidgets('dragging the header moves the window, a click opens settings', (
    tester,
  ) async {
    await showFocused(tester);
    final header = find.text('Builder').last;

    await tester.drag(header, const Offset(80, 30));
    await settle(tester);
    expect(calls, ['drag']);
    expect(find.text('Prompt'), findsNothing, reason: 'a drag is not a click');

    calls.clear();
    await tester.tap(header);
    await settle(tester);
    expect(calls, isEmpty);
    expect(find.text('Prompt'), findsOneWidget);
  });

  testWidgets('double-clicking an empty band zooms, a control does not', (
    tester,
  ) async {
    final harness = await showFocused(tester);
    // The sidebar's band, right of the traffic lights.
    const band = Offset(150, 20);
    await tester.tapAt(band);
    await tester.pump(const Duration(milliseconds: 100));
    await tester.tapAt(band);
    await settle(tester);
    expect(calls, ['zoom']);

    // The update's Update, in the sidebar's foot.
    await harness.apply(
      tester,
      focusedOn('p1', version: '2026.11.18-1600', latest: '2026.11.18-1700'),
    );
    await settle(tester);
    calls.clear();
    final update = tester.getCenter(find.text('Update'));
    await tester.tapAt(update);
    await tester.pump(const Duration(milliseconds: 100));
    await tester.tapAt(update);
    await settle(tester);
    expect(calls, isEmpty);
  });
}
