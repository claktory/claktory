// Settings → Devices' last rows: this Claktory's key, whole with Copy, and
// where devices look it up, changed in a dialog that sends
// SetRemoteAccess.lookup and shows Claktory's refusal in its words.
import 'package:factory_app/controls.dart' show Button, Toggle;
import 'package:factory_app/devices.dart' show DevicesSettings;
import 'package:factory_app/devices_more.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _key =
    '3f9a1c0d5e7b2a4c6d8e0f1a3b5c7d9e1f2a4b6c8d0e2f4a6b8c0d2e4f6a8e04b';

Workspace _workspace({Lookup? lookup, String key = _key}) => Workspace(
  remote: RemoteAccess(endpointId: key, lookup: lookup ?? Lookup(n0: true)),
);

Future<Harness> _pump(WidgetTester tester, Workspace snapshot) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  // A fresh tree: the window's overlay keeps its first entry otherwise.
  await tester.pumpWidget(const SizedBox());
  final harness = Harness(snapshot);
  await harness.show(
    tester,
    size: const Size(900, 1400),
    home: DevicesSettings(workspace: snapshot),
  );
  await pumpFrames(tester);
  return harness;
}

Finder _button(String label) => find.byWidgetPredicate(
  (widget) => widget is Button && widget.label == label,
);

VoidCallback? _action(WidgetTester tester, String label) =>
    tester.widget<Button>(_button(label)).onPressed;

Lookup? _asked(Harness harness) => harness.backend.sent
    .where((m) => m.hasSetRemoteAccess() && m.setRemoteAccess.hasLookup())
    .map((m) => m.setRemoteAccess.lookup)
    .lastOrNull;

Future<void> _change(WidgetTester tester) async {
  await tester.tap(_button('Change…'));
  await pumpFrames(tester);
}

void main() {
  group("this Claktory's key", () {
    testWidgets('shows whole, and Copy copies all of it', (tester) async {
      String? copied;
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        (call) async {
          if (call.method == 'Clipboard.setData') {
            copied = (call.arguments as Map)['text'] as String;
          }
          return null;
        },
      );
      addTearDown(
        () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          SystemChannels.platform,
          null,
        ),
      );
      await _pump(tester, _workspace());
      expect(find.text("This Claktory's key"), findsOneWidget);
      expect(find.text(_key), findsOneWidget);
      await tester.tap(_button('Copy'));
      await tester.pump();
      expect(copied, _key);
      expect(_button('Copied'), findsOneWidget);
      await tester.pump(const Duration(seconds: 2));
      expect(_button('Copy'), findsOneWidget);
    });

    testWidgets('with no key, no row', (tester) async {
      await _pump(tester, _workspace(key: ''));
      expect(find.text("This Claktory's key"), findsNothing);
      expect(find.text(lookupTitle), findsOneWidget);
    });
  });

  group('how devices find this Claktory', () {
    testWidgets('the row says what is chosen', (tester) async {
      await _pump(tester, _workspace());
      expect(find.text('Public directory'), findsOneWidget);
      await _pump(tester, _workspace(lookup: Lookup(none: true)));
      expect(find.text('Not published'), findsOneWidget);
      await _pump(
        tester,
        _workspace(
          lookup: Lookup(
            url: LookupUrl(url: 'https://lookup.example.com/pkarr', sign: true),
          ),
        ),
      );
      expect(find.text('Your server: lookup.example.com'), findsOneWidget);
    });

    testWidgets("Save waits for a change, then sends it: Don't publish", (
      tester,
    ) async {
      final harness = await _pump(tester, _workspace());
      await _change(tester);
      expect(find.text(lookupTitle), findsNWidgets(2));
      for (final choice in LookupChoice.values) {
        expect(find.bySemanticsLabel(choice.label), findsOneWidget);
      }
      expect(_action(tester, 'Save'), isNull);
      await tester.tap(find.text("Don't publish"));
      await pumpFrames(tester);
      await tester.tap(_button('Save'));
      await pumpFrames(tester);
      expect(_asked(harness), Lookup(none: true));
      // Saved, the dialog closes.
      expect(_button('Save'), findsNothing);
    });

    testWidgets('your own server: Save once the address reads as one, '
        'identifying this Claktory unless turned off', (tester) async {
      final harness = await _pump(tester, _workspace());
      await _change(tester);
      await tester.tap(find.text('Your own server'));
      await pumpFrames(tester);
      expect(find.text('Server address'), findsOneWidget);
      expect(tester.widget<Toggle>(find.byType(Toggle)).value, isTrue);
      expect(_action(tester, 'Save'), isNull);
      await tester.enterText(find.byType(EditableText), 'lookup');
      await pumpFrames(tester);
      expect(_action(tester, 'Save'), isNull);
      await tester.enterText(
        find.byType(EditableText),
        'https://lookup.example.com',
      );
      await pumpFrames(tester);
      await tester.tap(find.byType(Toggle));
      await pumpFrames(tester);
      await tester.tap(_button('Save'));
      await pumpFrames(tester);
      expect(
        _asked(harness),
        Lookup(url: LookupUrl(url: 'https://lookup.example.com', sign: false)),
      );
    });

    testWidgets("Claktory's refusal shows in its words, and the dialog stays", (
      tester,
    ) async {
      final harness = await _pump(tester, _workspace());
      await _change(tester);
      await tester.tap(find.text('Your own server'));
      await pumpFrames(tester);
      await tester.enterText(
        find.byType(EditableText),
        'http://lookup.example.com',
      );
      await pumpFrames(tester);
      const why =
          '"http://lookup.example.com/" isn\'t an https URL (plain http only '
          'on this computer: localhost, 127.0.0.1 or ::1).';
      harness.backend.refuse = why;
      await tester.tap(_button('Save'));
      await pumpFrames(tester);
      expect(find.textContaining("isn't an https URL"), findsOneWidget);
      expect(_button('Save'), findsOneWidget);
    });
  });
}
