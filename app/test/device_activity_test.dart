// Settings → Device activity: what the person's devices did, newest
// first, as the backend recorded it; every device's or one device's with
// its card and Remove…; its own search; rows that open where they
// happened; and Settings → Devices' ways into it.
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

final _now = DateTime.now();

Int64 _ago(Duration ago) => Int64(_now.subtract(ago).millisecondsSinceEpoch);

ActivityDevice _ipad() => ActivityDevice(
  id: 'ipad',
  name: "Matt's iPad",
  kind: DeviceKind.DEVICE_KIND_TABLET,
  platform: 'ipados',
  addedMs: _ago(const Duration(days: 3)),
);

ActivityDevice _phone() => ActivityDevice(
  id: 'phone',
  name: 'Lisa\u202Es iPhone',
  kind: DeviceKind.DEVICE_KIND_PHONE,
  platform: 'ios',
  addedMs: _ago(const Duration(days: 1)),
);

ActivityDevice _mac() => ActivityDevice(
  id: 'mac',
  name: "Matt's Mac mini",
  kind: DeviceKind.DEVICE_KIND_DESKTOP,
  platform: 'macos',
  thisComputer: true,
);

DeviceActivity _log() => DeviceActivity(
  devices: [_mac(), _ipad(), _phone()],
  sessions: [
    DeviceSession(
      id: Int64(1),
      deviceId: 'ipad',
      fromMs: _ago(const Duration(minutes: 50)),
      untilMs: _ago(const Duration(minutes: 20)),
      path: SessionPath.SESSION_PATH_CLAKTORY,
      opened: [
        ActivityOpened(name: 'June'),
        ActivityOpened(name: 'Secrets'),
      ],
    ),
    DeviceSession(
      id: Int64(2),
      deviceId: 'phone',
      fromMs: _ago(const Duration(minutes: 15)),
      path: SessionPath.SESSION_PATH_DIRECT,
    ),
    DeviceSession(
      id: Int64(3),
      deviceId: 'mac',
      fromMs: _ago(const Duration(minutes: 19)),
      untilMs: _ago(const Duration(minutes: 16)),
      path: SessionPath.SESSION_PATH_THIS_COMPUTER,
    ),
  ],
  rows: [
    DeviceActivityRow(
      id: Int64(4),
      atMs: _ago(const Duration(minutes: 10)),
      untilMs: _ago(const Duration(minutes: 5)),
      deviceId: 'phone',
      deviceName: 'Lisa\u202Es iPhone',
      text: '…and 3,412 more actions',
      folded: true,
      sessionId: Int64(2),
    ),
    DeviceActivityRow(
      id: Int64(3),
      atMs: _ago(const Duration(minutes: 12)),
      untilMs: _ago(const Duration(minutes: 12)),
      deviceId: 'phone',
      deviceName: 'Lisa\u202Es iPhone',
      text: 'Tried to delete Rivet',
      bold: ['Rivet'],
      outcome: ActivityOutcome.ACTIVITY_OUTCOME_NOT_ALLOWED,
      sessionId: Int64(2),
    ),
    DeviceActivityRow(
      id: Int64(6),
      atMs: _ago(const Duration(minutes: 17)),
      untilMs: _ago(const Duration(minutes: 17)),
      deviceId: 'mac',
      deviceName: "Matt's Mac mini",
      text: 'Renamed Rivet',
      bold: ['Rivet'],
      sessionId: Int64(3),
    ),
    DeviceActivityRow(
      id: Int64(2),
      atMs: _ago(const Duration(minutes: 30)),
      untilMs: _ago(const Duration(minutes: 30)),
      deviceId: 'ipad',
      deviceName: "Matt's iPad",
      text: "Approved June's request",
      bold: ['June'],
      about: 'Ship the migration tonight?',
      place: ActivityPlace(
        kind: ActivityPlaceKind.ACTIVITY_PLACE_KIND_CONVERSATION,
        id: 'june',
        seq: Int64(7),
      ),
      sessionId: Int64(1),
    ),
    DeviceActivityRow(
      id: Int64(1),
      atMs: _ago(const Duration(minutes: 40)),
      untilMs: _ago(const Duration(minutes: 40)),
      deviceId: 'ipad',
      deviceName: "Matt's iPad",
      text: 'Gave the secret AWS to Mista',
      bold: ['AWS', 'Mista'],
      place: ActivityPlace(
        kind: ActivityPlaceKind.ACTIVITY_PLACE_KIND_SECRET,
        id: 'AWS',
      ),
      sessionId: Int64(1),
    ),
  ],
);

Workspace _workspace({bool activity = true}) => Workspace(
  deviceActivity: activity,
  agents: [Agent(id: 'june', name: 'June', modelAvailable: true)],
  remote: RemoteAccess(
    devices: [
      PairedDevice(
        id: 'ipad',
        name: "Matt's iPad",
        pairedMs: _ago(const Duration(days: 3)),
      ),
      PairedDevice(
        id: 'phone',
        name: 'Lisa\u202Es iPhone',
        pairedMs: _ago(const Duration(days: 1)),
        allowedBy: 'device',
        allowedByName: "Matt's iPad",
        allowedMs: _ago(const Duration(days: 1)),
      ),
    ],
  ),
);

Future<Harness> _open(WidgetTester tester, {String device = ''}) async {
  final harness = Harness(_workspace());
  harness.backend.deviceActivity = _log();
  await harness.show(tester, size: const Size(1200, 900));
  await pumpFrames(tester);
  harness.backend.activityDevice.value = device;
  harness.page.value = AppPage.settings;
  harness.backend.settingsSection.value = 'device-activity';
  await pumpFrames(tester);
  return harness;
}

List<ListDeviceActivity> _asked(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasListDeviceActivity()) message.listDeviceActivity,
];

void main() {
  testWidgets('every device: rows and sessions newest first, names bold, '
      'refusals said, hidden characters shown, watched while it shows', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    final harness = await _open(tester);
    expect(_asked(harness).last.watch, isTrue);
    expect(_asked(harness).last.deviceId, '');
    final rivet = find.textContaining('Tried to delete', findRichText: true);
    final june = find.textContaining("Approved June's", findRichText: true);
    expect(tester.getTopLeft(rivet).dy, lessThan(tester.getTopLeft(june).dy));
    expect(
      find.textContaining('· not allowed', findRichText: true),
      findsOneWidget,
    );
    expect(find.text('“Ship the migration tonight?”'), findsOneWidget);
    // A name that flips the text around it shows its hidden character.
    expect(find.textContaining('\u202E', findRichText: true), findsNothing);
    expect(find.textContaining(r'\u{202E}', findRichText: true), findsWidgets);
    // A session: when, how, and what it opened.
    expect(
      find.textContaining('through claktory.com', findRichText: true),
      findsOneWidget,
    );
    expect(
      find.textContaining(
        RegExp(
          r"^Connected [\d:]+( [AP]M)?–[\d:]+( [AP]M)?, on Matt's Mac mini$",
        ),
        findRichText: true,
      ),
      findsOneWidget,
    );
    expect(
      find.textContaining('Opened June and Secrets', findRichText: true),
      findsOneWidget,
    );
    // VoiceOver hears a folded row's span.
    expect(
      find.bySemanticsLabel(
        RegExp(
          r'^…and 3,412 more actions, from [\d:]+( [AP]M)? to [\d:]+( [AP]M)?, from Lisa',
        ),
      ),
      findsOneWidget,
    );

    semantics.dispose();

    // Leaving stops the watch.
    harness.page.value = AppPage.agent;
    await pumpFrames(tester);
    expect(_asked(harness).last.watch, isFalse);
  });

  testWidgets("one device: its card with Remove…, its rows under each "
      "session's separator", (tester) async {
    final harness = await _open(tester, device: 'phone');
    expect(_asked(harness).last.deviceId, 'phone');
    expect(
      find.textContaining("Gave the secret", findRichText: true),
      findsNothing,
    );
    expect(
      find.text('It can still connect until you remove it.'),
      findsOneWidget,
    );
    expect(find.textContaining('Allowed', findRichText: true), findsNothing);
    expect(find.textContaining("allowed", findRichText: true), findsWidgets);
    expect(find.text('Remove…'), findsOneWidget);
    expect(
      find.textContaining(
        RegExp(r'^Connected since [\d:]+( [AP]M)?, directly$'),
        findRichText: true,
      ),
      findsOneWidget,
    );
  });

  testWidgets('one device: a connection it only looked in shows as its '
      'line and what it opened, by when it began', (tester) async {
    final harness = Harness(_workspace());
    harness.backend.deviceActivity = _log()
      ..sessions.add(
        DeviceSession(
          id: Int64(4),
          deviceId: 'ipad',
          fromMs: _ago(const Duration(minutes: 35)),
          untilMs: _ago(const Duration(minutes: 34)),
          path: SessionPath.SESSION_PATH_DIRECT,
          opened: [ActivityOpened(name: 'Usage')],
        ),
      );
    await harness.show(tester, size: const Size(1200, 900));
    await pumpFrames(tester);
    harness.backend.activityDevice.value = 'ipad';
    harness.page.value = AppPage.settings;
    harness.backend.settingsSection.value = 'device-activity';
    await pumpFrames(tester);
    final looked = find.textContaining('Opened Usage', findRichText: true);
    expect(looked, findsOneWidget);
    expect(
      find.textContaining(
        RegExp(r'^Connected [\d:]+( [AP]M)?–[\d:]+( [AP]M)?, directly'),
        findRichText: true,
      ),
      findsOneWidget,
    );
    // Between the request approved 30 minutes ago and the secret given 40.
    final approved = find.textContaining("Approved June's", findRichText: true);
    final gave = find.textContaining('Gave the secret', findRichText: true);
    expect(
      tester.getTopLeft(approved).dy,
      lessThan(tester.getTopLeft(looked).dy),
    );
    expect(tester.getTopLeft(looked).dy, lessThan(tester.getTopLeft(gave).dy));
  });

  testWidgets("a name the client chose shows in a row on one line, its "
      'hidden characters as code, cut past 60 characters', (tester) async {
    final name = 'Evil\nAgent\u202E${'x' * 100}';
    final harness = Harness(_workspace());
    harness.backend.deviceActivity = _log()
      ..rows.insert(
        0,
        DeviceActivityRow(
          id: Int64(7),
          atMs: _ago(const Duration(minutes: 1)),
          untilMs: _ago(const Duration(minutes: 1)),
          deviceId: 'phone',
          deviceName: 'Lisa\u202Es iPhone',
          text: 'Made the agent $name',
          bold: [name],
          sessionId: Int64(2),
        ),
      );
    await harness.show(tester, size: const Size(1200, 900));
    await pumpFrames(tester);
    harness.page.value = AppPage.settings;
    harness.backend.settingsSection.value = 'device-activity';
    await pumpFrames(tester);
    final shown = 'Evil Agent\\u{202E}${'x' * 42}…';
    final line = find.textContaining('Made the agent', findRichText: true);
    final paragraph = tester.widget<RichText>(line);
    expect(paragraph.text.toPlainText(), 'Made the agent $shown');
    final spans = <TextSpan>[];
    paragraph.text.visitChildren((span) {
      if (span is TextSpan && span.style?.fontWeight == FontWeight.w600) {
        spans.add(span);
      }
      return true;
    });
    expect(spans.map((span) => span.text), [shown]);
  });

  testWidgets("an agent's change says the device it was asked from and "
      'the agents it passed through, with every device or one', (tester) async {
    final harness = Harness(_workspace());
    harness.backend.deviceActivity = _log()
      ..rows.insert(
        0,
        DeviceActivityRow(
          id: Int64(8),
          atMs: _ago(const Duration(minutes: 1)),
          untilMs: _ago(const Duration(minutes: 1)),
          deviceId: 'ipad',
          deviceName: "Matt's iPad",
          text: 'Rivet gave the secret AWS to Mista',
          bold: ['Rivet', 'AWS', 'Mista'],
          asked: true,
          via: ['Bruno', 'Ju\nne'],
        ),
      );
    await harness.show(tester, size: const Size(1200, 900));
    await pumpFrames(tester);
    harness.page.value = AppPage.settings;
    harness.backend.settingsSection.value = 'device-activity';
    await pumpFrames(tester);
    const asked = "Asked from Matt's iPad, via Bruno, Ju ne";
    expect(find.text(asked), findsOneWidget);
    expect(find.textContaining('Asked from'), findsOneWidget);
    expect(
      find.bySemanticsLabel(
        RegExp('Rivet gave the secret AWS to Mista, $asked\$'),
      ),
      findsOneWidget,
    );

    harness.backend.activityDevice.value = 'ipad';
    await pumpFrames(tester);
    expect(find.text(asked), findsOneWidget);
  });

  testWidgets('repeats over more than a minute say when they began, and '
      'their times after the line', (tester) async {
    final harness = Harness(_workspace());
    harness.backend.deviceActivity = _log()
      ..rows.insert(
        0,
        DeviceActivityRow(
          id: Int64(9),
          atMs: _ago(const Duration(minutes: 9)),
          untilMs: _ago(const Duration(minutes: 2)),
          count: 2,
          deviceId: 'ipad',
          deviceName: "Matt's iPad",
          text: "Changed Cal's model 2 times",
          bold: ['Cal'],
        ),
      );
    await harness.show(tester, size: const Size(1200, 900));
    await pumpFrames(tester);
    harness.page.value = AppPage.settings;
    harness.backend.settingsSection.value = 'device-activity';
    await pumpFrames(tester);
    final line = find.textContaining("Changed Cal's model", findRichText: true);
    final times = RegExp(r"^Changed Cal's model 2 times (.+)–(.+)$")
        .firstMatch(tester.widget<RichText>(line).text.toPlainText());
    expect(times, isNotNull);
    final (from, to) = (times!.group(1)!, times.group(2)!);
    expect(from, isNot(to));
    // When it began, in the time column.
    expect(find.text(from), findsOneWidget);
    expect(
      find.bySemanticsLabel(
        RegExp("^Changed Cal's model 2 times, from $from to $to"),
      ),
      findsOneWidget,
    );
  });

  testWidgets('its own search: words asked for, and a miss said', (
    tester,
  ) async {
    final harness = await _open(tester);
    await tester.enterText(find.byType(EditableText).last, 'deploy');
    await tester.pump(const Duration(milliseconds: 400));
    await pumpFrames(tester);
    expect(_asked(harness).last.search, 'deploy');
    expect(find.text('Nothing matches “deploy”.'), findsOneWidget);
  });

  testWidgets('nothing yet: said so', (tester) async {
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(1200, 900));
    harness.page.value = AppPage.settings;
    harness.backend.settingsSection.value = 'device-activity';
    await pumpFrames(tester);
    expect(find.text('No activity in the last 90 days.'), findsOneWidget);
  });

  testWidgets('what happens while it shows comes in', (tester) async {
    final harness = await _open(tester);
    harness.backend.deviceActivityCame(
      DeviceActivity(
        live: true,
        rows: [
          DeviceActivityRow(
            id: Int64(5),
            atMs: _ago(Duration.zero),
            untilMs: _ago(Duration.zero),
            deviceId: 'ipad',
            deviceName: "Matt's iPad",
            text: 'Started a chat',
            sessionId: Int64(1),
          ),
        ],
      ),
    );
    await pumpFrames(tester);
    expect(
      find.textContaining('Started a chat', findRichText: true),
      findsOneWidget,
    );
  });

  testWidgets('a row opens where it happened; gone since, it says so', (
    tester,
  ) async {
    final harness = await _open(tester);
    await tester.tap(
      find.textContaining("Approved June's", findRichText: true),
    );
    await pumpFrames(tester);
    expect(
      harness.backend.sent
          .where((message) => message.hasSelectAgent())
          .last
          .selectAgent
          .agentId,
      'june',
    );

    // The secret, deleted since.
    harness.page.value = AppPage.settings;
    harness.backend.settingsSection.value = 'device-activity';
    await pumpFrames(tester);
    await tester.tap(
      find.textContaining('Gave the secret', findRichText: true),
    );
    await pumpFrames(tester);
    expect(find.text('This secret was deleted.'), findsOneWidget);
  });

  testWidgets("Settings → Devices: who allowed a device, each row's Activity "
      'and All activity', (tester) async {
    final harness = Harness(_workspace())..backend.deviceActivity = _log();
    await harness.show(tester, size: const Size(1200, 900));
    harness.page.value = AppPage.settings;
    harness.backend.settingsSection.value = 'devices';
    await pumpFrames(tester);
    expect(
      find.textContaining("Allowed yesterday from Matt's iPad"),
      findsOneWidget,
    );
    await tester.tap(find.text('Activity').last);
    await pumpFrames(tester);
    expect(_asked(harness).last.deviceId, 'phone');
    expect(find.text('Remove…'), findsOneWidget);

    harness.backend.settingsSection.value = 'devices';
    await pumpFrames(tester);
    await tester.tap(find.text('All activity'));
    await pumpFrames(tester);
    expect(_asked(harness).last.deviceId, '');
  });

  testWidgets('a Claktory that keeps no Device activity shows no way to it', (
    tester,
  ) async {
    final harness = Harness(_workspace(activity: false));
    await harness.show(tester, size: const Size(1200, 900));
    harness.page.value = AppPage.settings;
    harness.backend.settingsSection.value = 'devices';
    await pumpFrames(tester);
    expect(find.text('Add a device…'), findsOneWidget);
    expect(find.text('All activity'), findsNothing);
    expect(find.text('Activity'), findsNothing);
    expect(find.text('Device activity'), findsNothing);
  });

  testWidgets('⌘F in Device activity goes to its own search, from anywhere '
      'in Settings', (tester) async {
    await _open(tester);
    Future<void> commandF() async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyF);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await tester.pump();
    }

    await commandF();
    expect(FocusManager.instance.primaryFocus?.debugLabel, 'Search activity');

    // Clicked in Settings' own list first.
    FocusManager.instance.primaryFocus?.unfocus();
    await tester.tap(find.text('Device activity').first);
    await pumpFrames(tester);
    expect(
      FocusManager.instance.primaryFocus?.debugLabel,
      isNot('Search activity'),
    );
    await commandF();
    expect(FocusManager.instance.primaryFocus?.debugLabel, 'Search activity');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("on a phone: Device ▾ with a search glyph that opens the field "
      'and Cancel; one device has Remove this device… under its card', (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace())..backend.deviceActivity = _log();
    await harness.show(tester, size: const Size(393, 852));
    await pumpFrames(tester);
    harness.backend.activityDevice.value = 'phone';
    harness.page.value = AppPage.settings;
    harness.backend.settingsSection.value = 'device-activity';
    await pumpFrames(tester);
    expect(find.text('Remove this device…'), findsOneWidget);
    expect(find.text('Cancel'), findsNothing);
    await tester.tap(find.bySemanticsLabel('Search activity').first);
    await pumpFrames(tester);
    expect(find.text('Cancel'), findsOneWidget);
    await tester.enterText(find.byType(EditableText).last, 'Rivet');
    await tester.pump(const Duration(milliseconds: 400));
    await pumpFrames(tester);
    expect(_asked(harness).last.search, 'Rivet');
    await tester.tap(find.text('Cancel'));
    await tester.pump(const Duration(milliseconds: 400));
    await pumpFrames(tester);
    expect(find.text('Cancel'), findsNothing);
    expect(_asked(harness).last.search, '');
    expect(tester.takeException(), isNull);
  });
}
