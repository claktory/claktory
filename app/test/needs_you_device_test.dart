// A device waiting to be allowed on this Claktory is in Needs you: named
// as it calls itself, with what to do if it isn't the person's, and
// allowed only with the number its screen shows, typed here and checked
// by the backend.
import 'package:factory_app/card_answer.dart'
    show AnswerDock, CardAnswer, UnderHead;
import 'package:factory_app/backend.dart' show RequestFailure;
import 'package:factory_app/controls.dart' show Button, ExtensionGlyph;
import 'package:factory_app/identity.dart' show TextStyles;
import 'package:factory_app/inbox.dart';
import 'package:factory_app/pairing.dart'
    show AllowDeviceCard, DeviceNumberField;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/mobile/metrics.dart' show TypeScale;
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:factory_app/mobile/needs_you_phone.dart' show phoneThumbDockKey;
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace({List<PendingDevice>? devices}) => Workspace(
  agents: [
    Agent(
      id: 'rivet',
      name: 'Rivet',
      modelAvailable: true,
      status: AgentStatus.AGENT_STATUS_IDLE,
    ),
  ],
  remote: RemoteAccess(
    on: true,
    pendingDevices:
        devices ??
        [
          PendingDevice(
            deviceId: 'd4',
            name: 'Evil\u202ENa',
            number: '0427',
            requestedMs: Int64(DateTime.now().millisecondsSinceEpoch),
          ),
        ],
  ),
);

Finder _inNeedsYou(Finder finder) =>
    find.descendant(of: find.byType(InboxView), matching: finder);

Finder get _numberField => _inNeedsYou(
  find.descendant(
    of: find.byType(DeviceNumberField),
    matching: find.byType(EditableText),
  ),
);

void main() {
  test('one item per waiting device, while it waits', () {
    expect(needsYouCount(_workspace()), 1);
    expect(
      needsYouCount(
        _workspace(
          devices: [
            PendingDevice(deviceId: 'd4'),
            PendingDevice(deviceId: 'd5'),
          ],
        ),
      ),
      2,
    );
    expect(needsYouCount(_workspace(devices: [])), 0);
    expect(
      needsYouItems(_workspace()).single.key,
      'device:d4',
      reason: 'one of its own',
    );
  });

  testWidgets("on a Mac, a click on its row (which takes the keys there) "
      'still puts the number field in focus, and so does the next request '
      'opened in its place', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final now = Int64(DateTime.now().millisecondsSinceEpoch);
    final harness = Harness(
      _workspace(
        devices: [
          PendingDevice(
            deviceId: 'd4',
            name: 'Studio',
            number: '0427',
            requestedMs: now,
          ),
          PendingDevice(
            deviceId: 'd5',
            name: 'Laptop',
            number: '1188',
            requestedMs: now,
          ),
        ],
      ),
    );
    await harness.show(tester);
    await settle(tester);
    harness.page.value = AppPage.inbox;
    await settle(tester);

    final row = _inNeedsYou(
      find.textContaining('Allow a new device?', findRichText: true),
    ).first;
    await tester.tap(row, kind: PointerDeviceKind.mouse);
    await pumpFrames(tester);
    final field = tester.widget<EditableText>(_numberField);
    expect(field.focusNode.hasFocus, isTrue);
  });

  testWidgets('another request opened in the same card puts the field in '
      'focus again', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    PendingDevice device(String id) => PendingDevice(
      deviceId: id,
      name: 'Studio $id',
      number: '0427',
      requestedMs: Int64(DateTime.now().millisecondsSinceEpoch),
    );
    final shown = ValueNotifier(device('d4'));
    addTearDown(shown.dispose);
    await Harness(_workspace()).show(
      tester,
      home: ValueListenableBuilder(
        valueListenable: shown,
        builder: (context, device, _) => AllowDeviceCard(device: device),
      ),
    );
    await pumpFrames(tester);
    expect(
      tester.widget<EditableText>(find.byType(EditableText)).focusNode.hasFocus,
      isTrue,
    );

    FocusManager.instance.primaryFocus?.unfocus();
    await tester.pump();
    shown.value = device('d5');
    await pumpFrames(tester);
    expect(
      tester.widget<EditableText>(find.byType(EditableText)).focusNode.hasFocus,
      isTrue,
    );
  });

  testWidgets('it opens to Allow with the number typed; a wrong one says '
      'so, the right one allows it', (tester) async {
    final harness = Harness(_workspace());
    await harness.show(tester);
    await settle(tester);
    harness.page.value = AppPage.inbox;
    await settle(tester);

    final line = _inNeedsYou(
      find.textContaining('Allow a new device?', findRichText: true),
    );
    expect(line, findsOneWidget);
    await tester.tap(line);
    await pumpFrames(tester);
    // Its own name, quoted as its words, with what reorders text shown by
    // its code; never the number it shows.
    expect(
      _inNeedsYou(find.textContaining('“Evil\\u{202E}Na” wants to connect')),
      findsOneWidget,
    );
    expect(_inNeedsYou(find.textContaining('\u202E')), findsNothing);
    expect(_inNeedsYou(find.textContaining('0427')), findsNothing);
    expect(
      _inNeedsYou(
        find.text(
          "If you didn't just set up a new device, don't allow it. Someone "
          'may be using your email: secure it.',
        ),
      ),
      findsOneWidget,
    );
    expect(_inNeedsYou(find.text('Go to conversation')), findsNothing);

    // Opened by the person, the field has the focus: the digits go
    // straight in, and the line says what Allow waits for.
    final field = tester.widget<EditableText>(_numberField);
    expect(field.focusNode.hasFocus, isTrue);
    expect(
      _inNeedsYou(find.textContaining('Type the number')),
      findsOneWidget,
      reason: 'the name in quotes, its reordering shown by its code',
    );
    final allow = _inNeedsYou(find.widgetWithText(Button, 'Allow'));
    expect(tester.widget<Button>(allow).onPressed, isNull);
    harness.backend.refuse = "That's not the number Evil shows. 2 tries left.";
    await tester.enterText(_numberField, '1111');
    await pumpFrames(tester);
    expect(_inNeedsYou(find.textContaining('Type the number')), findsNothing);
    await tester.tap(allow);
    await pumpFrames(tester);
    expect(harness.last.approveDevice.number, '1111');
    expect(
      _inNeedsYou(find.text("That's not the number Evil shows. 2 tries left.")),
      findsOneWidget,
    );
    // The wrong number stays, all of it selected, in the focused field: the
    // next digit typed replaces it.
    expect(field.controller.text, '1111');
    expect(
      field.controller.selection,
      const TextSelection(baseOffset: 0, extentOffset: 4),
    );
    expect(field.focusNode.hasFocus, isTrue);
    await tester.enterText(_numberField, '0');
    await pumpFrames(tester);
    expect(
      _inNeedsYou(find.textContaining('tries left')),
      findsNothing,
      reason: 'typing again takes the error away',
    );
    expect(_inNeedsYou(find.textContaining('Type the number')), findsOneWidget);

    harness.backend.refuse = null;
    await tester.enterText(_numberField, '0427');
    await pumpFrames(tester);
    await tester.tap(allow);
    await pumpFrames(tester);
    expect(harness.last.approveDevice.deviceId, 'd4');
    expect(harness.last.approveDevice.number, '0427');
    // Let in: it no longer waits, and says how it ended here.
    harness.backend.workspace.apply(_workspace(devices: []));
    await pumpFrames(tester);
    expect(needsYouCount(harness.backend.workspace.workspace), 0);
    expect(_inNeedsYou(find.text('Allowed.')), findsOneWidget);
  });

  testWidgets("Don't allow turns it away", (tester) async {
    final harness = Harness(_workspace());
    await harness.show(tester);
    await settle(tester);
    harness.page.value = AppPage.inbox;
    await settle(tester);
    await tester.tap(
      _inNeedsYou(
        find.textContaining('Allow a new device?', findRichText: true),
      ),
    );
    await pumpFrames(tester);
    await tester.tap(_inNeedsYou(find.text("Don't allow")));
    await pumpFrames(tester);
    expect(harness.last.denyDevice.deviceId, 'd4');
  });

  testWidgets('a third wrong number: the backend turned it away, and its '
      'words stay once it no longer waits', (tester) async {
    final harness = Harness(_workspace());
    await harness.show(tester);
    await settle(tester);
    harness.page.value = AppPage.inbox;
    await settle(tester);
    await tester.tap(
      _inNeedsYou(
        find.textContaining('Allow a new device?', findRichText: true),
      ),
    );
    await pumpFrames(tester);
    const away =
        "That's not the number Evil shows, a third time, so it was turned "
        'away. To add it, make a new code.';
    harness.backend.refuse = away;
    await tester.enterText(_numberField, '9999');
    await pumpFrames(tester);
    await tester.tap(_inNeedsYou(find.widgetWithText(Button, 'Allow')));
    await pumpFrames(tester);
    harness.backend.workspace.apply(_workspace(devices: []));
    await pumpFrames(tester);
    expect(_inNeedsYou(find.text(away)), findsOneWidget);
  });

  testWidgets('the same device asking again starts afresh: nothing typed, '
      'no error or ending from the last request (row 264)', (tester) async {
    final harness = Harness(_workspace());
    await harness.show(tester);
    await settle(tester);
    harness.page.value = AppPage.inbox;
    await settle(tester);
    await tester.tap(
      _inNeedsYou(
        find.textContaining('Allow a new device?', findRichText: true),
      ),
    );
    await pumpFrames(tester);
    harness.backend.refuse = "That's not the number Evil shows. 2 tries left.";
    await tester.enterText(_numberField, '1111');
    await pumpFrames(tester);
    await tester.tap(_inNeedsYou(find.widgetWithText(Button, 'Allow')));
    await pumpFrames(tester);
    harness.backend.refuse = null;
    await tester.enterText(_numberField, '3903');
    await pumpFrames(tester);
    expect(tester.widget<EditableText>(_numberField).controller.text, '3903');

    // It stops waiting, then pairs again: a new number, a new time.
    harness.backend.workspace.apply(_workspace(devices: []));
    await pumpFrames(tester);
    harness.backend.workspace.apply(
      _workspace(
        devices: [
          PendingDevice(
            deviceId: 'd4',
            name: 'Evil',
            number: '1857',
            requestedMs: Int64(DateTime.now().millisecondsSinceEpoch + 1000),
          ),
        ],
      ),
    );
    await pumpFrames(tester);
    expect(tester.widget<EditableText>(_numberField).controller.text, isEmpty);
    expect(
      tester
          .widget<Button>(_inNeedsYou(find.widgetWithText(Button, 'Allow')))
          .onPressed,
      isNull,
    );
    expect(_inNeedsYou(find.textContaining('tries left')), findsNothing);
  });

  for (final headed in [false, true]) {
    testWidgets(
      headed
          ? 'under a head that names it: no glyph or name of its own, what '
                'it asks once'
          : 'on its own: the glyph, its name in quotes, signed in as you, and '
                'what it asks, once',
      (tester) async {
        final harness = Harness(_workspace());
        final answer = ValueNotifier<CardAnswer?>(null);
        addTearDown(answer.dispose);
        await harness.show(
          tester,
          home: AnswerDock(
            answer: answer,
            bare: headed,
            child: SingleChildScrollView(
              child: AllowDeviceCard(
                device: PendingDevice(
                  deviceId: 'd4',
                  name: "Matt's iPad",
                  kind: DeviceKind.DEVICE_KIND_TABLET,
                  number: '0427',
                  signedIn: true,
                ),
              ),
            ),
          ),
        );
        await settle(tester);
        expect(find.text('“Matt\'s iPad” wants to connect'), findsOneWidget);
        expect(
          find.textContaining('signed in as you', findRichText: true),
          headed ? findsNothing : findsOneWidget,
        );
        expect(
          find.byWidgetPredicate(
            (w) => w is ExtensionGlyph && w.icon == 'tablet',
          ),
          headed ? findsNothing : findsOneWidget,
        );
        // Either way: the warning, the field, and what Allow waits for.
        expect(
          find.textContaining("If you didn't just set up a new device"),
          findsOneWidget,
        );
        if (headed) {
          expect(
            answer.value!.line,
            'Type the number “Matt\'s iPad” shows.',
            reason: "the dock's row says it",
          );
        } else {
          expect(
            find.text('Type the number “Matt\'s iPad” shows.'),
            findsOneWidget,
          );
          expect(
            tester
                .widget<Button>(find.widgetWithText(Button, "Don't allow"))
                .filled,
            isTrue,
          );
        }
      },
    );
  }

  testWidgets("under Needs you's opened row: its head names the device, the "
      'card keeps its own row', (tester) async {
    final harness = Harness(_workspace());
    await harness.show(
      tester,
      home: UnderHead(
        child: SingleChildScrollView(
          child: AllowDeviceCard(
            device: PendingDevice(
              deviceId: 'd4',
              name: "Matt's iPad",
              kind: DeviceKind.DEVICE_KIND_TABLET,
              number: '0427',
              signedIn: true,
            ),
          ),
        ),
      ),
    );
    await settle(tester);
    expect(find.text('“Matt\'s iPad” wants to connect'), findsOneWidget);
    expect(
      find.textContaining('signed in as you', findRichText: true),
      findsNothing,
    );
    expect(find.byType(ExtensionGlyph), findsNothing);
    expect(find.text('Type the number “Matt\'s iPad” shows.'), findsOneWidget);
    expect(find.widgetWithText(Button, "Don't allow"), findsOneWidget);
    expect(find.widgetWithText(Button, 'Allow'), findsOneWidget);
  });

  testWidgets('on a phone\'s page its row is the dock\'s, under the thumb: '
      'Allow only with four digits, a wrong number refused there too', (
    tester,
  ) async {
    final harness = Harness(_workspace());
    final answer = ValueNotifier<CardAnswer?>(null);
    addTearDown(answer.dispose);
    await harness.show(
      tester,
      home: AnswerDock(
        answer: answer,
        bare: true,
        child: SingleChildScrollView(
          child: AllowDeviceCard(
            device: PendingDevice(
              deviceId: 'd4',
              name: "Matt's iPad",
              number: '0427',
            ),
          ),
        ),
      ),
    );
    await settle(tester);
    expect(find.byType(Button), findsNothing, reason: 'no buttons of its own');
    var docked = answer.value!;
    expect(docked.docked, isFalse, reason: 'it keeps its field');
    expect(docked.rowDocked, isTrue);
    expect((docked.yes, docked.no), ('Allow', "Don't allow"));
    expect(docked.onYes, isNull);
    expect(docked.line, 'Type the number “Matt\'s iPad” shows.');

    final field = find.descendant(
      of: find.byType(DeviceNumberField),
      matching: find.byType(EditableText),
    );
    await tester.enterText(field, '1111');
    await pumpFrames(tester);
    docked = answer.value!;
    expect(docked.line, isNull);
    harness.backend.refuse = "That's not the number Matt's iPad shows.";
    await expectLater(docked.onYes!(), throwsA(isA<RequestFailure>()));
    await pumpFrames(tester);
    expect(answer.value!.error, "That's not the number Matt's iPad shows.");
    expect(harness.last.approveDevice.number, '1111');
  });

  testWidgets('on a phone the digits are large and monospaced, all four in '
      'sight', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(375, 667));
    harness.page.value = AppPage.inbox;
    await pumpFrames(tester);
    await tester.tap(
      find.textContaining('Allow a new device?', findRichText: true).first,
    );
    await pumpFrames(tester);
    final field = find.descendant(
      of: find.byType(DeviceNumberField),
      matching: find.byType(EditableText),
    );
    await tester.enterText(field, '0427');
    await pumpFrames(tester);
    _expectLargeDigitsInSight(tester, field);
  });

  testWidgets('on an SE at the largest text with the number pad up, the '
      'field, the line and both buttons stay in sight, and Allow allows', (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    tester.platformDispatcher.textScaleFactorTestValue = 3.1;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(375, 667));
    harness.page.value = AppPage.inbox;
    await pumpFrames(tester);
    await tester.tap(
      find.textContaining('Allow a new device?', findRichText: true).first,
    );
    await pumpFrames(tester);
    final field = find.descendant(
      of: find.byType(DeviceNumberField),
      matching: find.byType(EditableText),
    );
    await tester.showKeyboard(field);
    // An SE's number pad.
    tester.view.viewInsets = FakeViewPadding(
      bottom: 216 * tester.view.devicePixelRatio,
    );
    addTearDown(tester.view.resetViewInsets);
    await tester.enterText(field, '482');
    await pumpFrames(tester);
    expect(tester.takeException(), isNull);
    final dock = find.byKey(phoneThumbDockKey);
    Finder inDock(String text) =>
        find.descendant(of: dock, matching: find.textContaining(text));
    expect(field.hitTestable(), findsOneWidget);
    expect(inDock('Type the number').hitTestable(), findsOneWidget);
    expect(inDock("Don't allow").hitTestable(), findsOneWidget);
    expect(inDock('Allow').hitTestable(), findsWidgets);
    await tester.enterText(field, '0427');
    await pumpFrames(tester);
    _expectLargeDigitsInSight(tester, field);
    await tester.tap(find.descendant(of: dock, matching: find.text('Allow')));
    await pumpFrames(tester);
    expect(harness.last.approveDevice.number, '0427');
  });

  testWidgets("on a phone, a wrong number sent with the dock's Allow says "
      'so on screen, by the field, and is read out', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final semantics = tester.ensureSemantics();
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(375, 667));
    harness.page.value = AppPage.inbox;
    await pumpFrames(tester);
    await tester.tap(
      find.textContaining('Allow a new device?', findRichText: true).first,
    );
    await pumpFrames(tester);
    final field = find.descendant(
      of: find.byType(DeviceNumberField),
      matching: find.byType(EditableText),
    );
    await tester.enterText(field, '1111');
    await pumpFrames(tester);
    const refused = "That's not the number Evil shows. 2 tries left.";
    harness.backend.refuse = refused;
    final dock = find.byKey(phoneThumbDockKey);
    await tester.tap(find.descendant(of: dock, matching: find.text('Allow')));
    await pumpFrames(tester);
    expect(harness.last.approveDevice.number, '1111');
    final words = find.text(refused);
    expect(words.hitTestable(), findsOneWidget);
    expect(
      tester.getSemantics(words),
      isSemantics(label: refused, isLiveRegion: true),
    );
    semantics.dispose();
  });

  testWidgets('the number field offers no code from Messages or Mail: the '
      "number is read off the new device's screen", (tester) async {
    final harness = Harness(_workspace());
    await harness.show(
      tester,
      home: AllowDeviceCard(
        device: PendingDevice(deviceId: 'd4', name: 'iPad', number: '0427'),
      ),
    );
    await settle(tester);
    final field = tester.widget<EditableText>(
      find.descendant(
        of: find.byType(DeviceNumberField),
        matching: find.byType(EditableText),
      ),
    );
    expect(
      field.autofillHints ?? const <String>[],
      isNot(contains('one-time-code')),
    );
    expect(field.autofillHints ?? const <String>[], isEmpty);
    expect(field.autocorrect, isFalse);
    expect(field.enableSuggestions, isFalse);
  });

  testWidgets('a tablet asking shows as a tablet', (tester) async {
    final harness = Harness(
      _workspace(
        devices: [
          PendingDevice(
            deviceId: 'd4',
            name: 'iPad',
            kind: DeviceKind.DEVICE_KIND_TABLET,
            number: '0427',
          ),
        ],
      ),
    );
    await harness.show(tester);
    await settle(tester);
    harness.page.value = AppPage.inbox;
    await settle(tester);
    expect(
      _inNeedsYou(
        find.byWidgetPredicate(
          (w) => w is ExtensionGlyph && w.icon == 'tablet',
        ),
      ),
      findsOneWidget,
    );
  });

  testWidgets('at the largest text size the field still shows all four '
      'digits (row 265)', (tester) async {
    late double plain;
    late double largest;
    late double digits;
    await tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: Builder(
          builder: (context) {
            plain = DeviceNumberField.widthFor(context, least: 120);
            return MediaQuery(
              data: MediaQuery.of(context)
                  .copyWith(textScaler: const TextScaler.linear(3.1)),
              child: Builder(
                builder: (context) {
                  largest = DeviceNumberField.widthFor(context, least: 120);
                  final painter = TextPainter(
                    text: TextSpan(
                      text: '0000',
                      style: TypeScale.of(context).body,
                    ),
                    textDirection: TextDirection.ltr,
                    textScaler: MediaQuery.textScalerOf(context),
                  )..layout();
                  digits = painter.width;
                  painter.dispose();
                  return const SizedBox();
                },
              ),
            );
          },
        ),
      ),
    );
    expect(plain, 120, reason: 'as before at the usual size');
    expect(largest, greaterThan(digits + 2 * 16));
  });
}

/// The digits typed in [field] are large and monospaced, as the other
/// device shows them, and all four are in sight at once.
void _expectLargeDigitsInSight(WidgetTester tester, Finder field) {
  final editable = tester.widget<EditableText>(field);
  expect(editable.style.fontFamily, TextStyles.mono);
  expect(editable.style.fontSize, 28);
  final typed = TextPainter(
    text: TextSpan(text: editable.controller.text, style: editable.style),
    textDirection: TextDirection.ltr,
    textScaler: MediaQuery.textScalerOf(tester.element(field)),
  )..layout();
  addTearDown(typed.dispose);
  expect(editable.controller.text, hasLength(4));
  expect(tester.getSize(field).width, greaterThanOrEqualTo(typed.width));
}
