// Settings → Security: containing agents' commands, on by default, turned
// off only after asking; where this computer can't contain them, why, and
// the steps that fix it. And Claktory's alerts about it in Needs you, which
// open Settings → Security.
import 'package:factory_app/controls.dart'
    show Button, Chevron, ExtensionGlyph, Toggle;
import 'package:factory_app/name_role_line.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/security_settings.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace({
  String os = 'macos',
  bool on = true,
  bool available = true,
  bool chosen = false,
  String unavailable = '',
  String setup = '',
  bool restarts = false,
  List<Alert> alerts = const [],
}) => Workspace(
  os: os,
  settings: Settings(
    name: 'Studio',
    commandContainment: on,
    commandContainmentAvailable: available,
    commandContainmentChosen: chosen,
    commandContainmentUnavailable: unavailable,
    commandContainmentSetup: setup,
    commandContainmentSetupRestarts: restarts,
  ),
  alerts: alerts,
  alertsUnread: alerts.length,
);

const _kernel =
    'On this version of Linux, your desktop could run commands for agents '
    "outside their sandbox. Linux 6.12 or later, such as Ubuntu's newer "
    'kernel, can block it.';

Future<Harness> _security(WidgetTester tester, Workspace workspace) async {
  final harness = Harness(workspace);
  await harness.show(tester, size: const Size(1200, 900));
  await settle(tester);
  harness.page.value = AppPage.settings;
  await settle(tester);
  harness.backend.settingsSection.value = securitySection;
  await settle(tester);
  return harness;
}

List<bool> _sets(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasSetCommandContainment()) message.setCommandContainment.on,
];

Toggle _toggle(WidgetTester tester) => tester.widget<Toggle>(
  find.byWidgetPredicate(
    (w) => w is Toggle && w.label == "Contain agents' commands",
  ),
);

Alert _notice(
  ContainmentNotice notice, {
  String title = '',
  String text = '',
}) => Alert(
  id: 'a1',
  fromName: 'Studio',
  title: title,
  text: text,
  containmentNotice: notice,
  sentMs: Int64(DateTime.now().millisecondsSinceEpoch),
);

void main() {
  testWidgets('on a Mac: on, saying what it costs; turning it off asks '
      'first, and on again sends at once', (tester) async {
    final harness = await _security(tester, _workspace());
    expect(_toggle(tester).value, isTrue);
    expect(
      find.text(
        "Keeps what agents run away from Claktory's keys, your clipboard and "
        'anything that runs later as you. Agents then ask you to run Homebrew '
        'installs, Docker and your own servers.',
      ),
      findsOneWidget,
    );

    _toggle(tester).onChanged!(false);
    await settle(tester);
    expect(find.text('Turn off containment?'), findsOneWidget);
    expect(
      find.text("Agents' commands run uncontained until you turn it on again."),
      findsOneWidget,
    );
    await tester.tap(find.text('Turn off').last);
    await settle(tester);
    expect(_sets(harness), [false]);

    await harness.apply(tester, _workspace(on: false, chosen: true));
    await settle(tester);
    _toggle(tester).onChanged!(true);
    await settle(tester);
    expect(_sets(harness), [false, true]);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('Linux that can\'t contain yet: the switch disabled, why, the '
      'command with Copy and what happens after the restart; fixed, it says '
      'it turned on', (tester) async {
    final harness = await _security(
      tester,
      _workspace(
        os: 'linux',
        on: false,
        available: false,
        unavailable: _kernel,
        setup: 'sudo apt install linux-generic-hwe-24.04 && sudo reboot',
        restarts: true,
      ),
    );
    expect(_toggle(tester).onChanged, isNull);
    expect(
      find.textContaining('Agents then ask you to run Docker and your own'),
      findsOneWidget,
    );
    expect(find.text('Not available on this computer yet.'), findsOneWidget);
    expect(find.text(_kernel), findsOneWidget);
    expect(
      find.text(
        '1. Run this in a terminal on this computer. It asks for your '
        'password, then restarts the computer.',
      ),
      findsOneWidget,
    );
    expect(
      find.text('sudo apt install linux-generic-hwe-24.04 && sudo reboot'),
      findsOneWidget,
    );
    expect(find.text('Copy'), findsOneWidget);
    // Never chosen: it turns on by itself.
    expect(
      find.text(
        '2. After the restart, Claktory starts again with your agents, and '
        'containment turns on.',
      ),
      findsOneWidget,
    );

    await harness.apply(tester, _workspace(os: 'linux'));
    await settle(tester);
    expect(find.text('On now.'), findsOneWidget);
    expect(find.text('Not available on this computer yet.'), findsNothing);
    expect(_toggle(tester).value, isTrue);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("Ubuntu's AppArmor step needs no restart; turned off by the "
      'person, they turn it on again; with no command, the reason alone', (
    tester,
  ) async {
    final harness = await _security(
      tester,
      _workspace(
        os: 'linux',
        on: false,
        available: false,
        chosen: true,
        unavailable:
            'Ubuntu blocks what containing commands needs until you allow '
            'it, once.',
        setup: 'sudo install-claktory-apparmor',
      ),
    );
    expect(
      find.text(
        '1. Run this in a terminal on this computer. It asks for your '
        'password.',
      ),
      findsOneWidget,
    );
    expect(
      find.text('2. Within a minute, you can turn it on here.'),
      findsOneWidget,
    );

    await harness.apply(
      tester,
      _workspace(os: 'linux', on: false, chosen: true),
    );
    await settle(tester);
    expect(find.text('Available now.'), findsOneWidget);
    expect(_toggle(tester).value, isFalse);
    expect(_toggle(tester).onChanged, isNotNull);

    await harness.apply(
      tester,
      _workspace(
        os: 'linux',
        on: false,
        available: false,
        chosen: true,
        unavailable:
            "This computer's Linux is too old: containing commands needs "
            'Linux 6.2 or later.',
      ),
    );
    await settle(tester);
    expect(find.text('Not available on this computer.'), findsOneWidget);
    expect(find.text('Copy'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('seen from another device, the steps name the computer', (
    tester,
  ) async {
    final harness = Harness(
      _workspace(
        os: 'linux',
        on: false,
        available: false,
        unavailable: _kernel,
        setup: 'sudo apt install linux-generic-hwe-24.04 && sudo reboot',
        restarts: true,
      ),
      localBackend: false,
    );
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);
    harness.page.value = AppPage.settings;
    await settle(tester);
    harness.backend.settingsSection.value = securitySection;
    await settle(tester);
    expect(
      find.textContaining('Run this in a terminal on Studio.'),
      findsOneWidget,
    );
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('a Windows Claktory has no Security section', (tester) async {
    final harness = Harness(_workspace(os: 'windows'));
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);
    harness.page.value = AppPage.settings;
    await settle(tester);
    expect(find.text('Security'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  group("Claktory's alerts", () {
    testWidgets('that it turned on: from Claktory · Security with a shield, '
        'and a click opens Settings → Security and reads it', (tester) async {
      final harness = Harness(
        _workspace(
          alerts: [
            _notice(
              ContainmentNotice.CONTAINMENT_NOTICE_TURNED_ON,
              title: "Claktory now contains agents' commands",
              text: 'Turn it off in Settings → Security.',
            ),
          ],
        ),
      );
      await harness.show(tester, size: const Size(1200, 900));
      await settle(tester);
      harness.page.value = AppPage.inbox;
      await pumpFrames(tester);
      expect(
        find.byWidgetPredicate(
          (w) =>
              w is NameRoleLine && w.name == 'Claktory' && w.role == 'Security',
        ),
        findsOneWidget,
      );
      await tester.tap(find.text("Claktory now contains agents' commands"));
      await settle(tester);
      expect(harness.page.value, AppPage.settings);
      expect(find.text("Contain agents' commands"), findsWidgets);
      expect(
        [
          for (final message in harness.backend.sent)
            if (message.hasReadAlerts()) ...message.readAlerts.ids,
        ],
        ['a1'],
      );
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets('commands stopped: Turn off containment… asks first, Open '
        'Settings goes to the fix, and neither reads it', (tester) async {
      final harness = Harness(
        _workspace(
          os: 'linux',
          alerts: [
            Alert(
              id: 'a2',
              fromName: 'Studio',
              title: "Agents can't run commands on Studio",
              text:
                  '$_kernel Fix it in Settings → Security, or turn off '
                  'containment to let commands run uncontained.',
              containment: true,
              sentMs: Int64(DateTime.now().millisecondsSinceEpoch),
            ),
          ],
        ),
      );
      await harness.show(tester, size: const Size(1200, 900));
      await settle(tester);
      harness.page.value = AppPage.inbox;
      await pumpFrames(tester);
      final turnOff = find.byWidgetPredicate(
        (w) => w is Button && w.label == 'Turn off containment…',
      );
      expect(tester.widget<Button>(turnOff).filled, isTrue);
      await tester.tap(turnOff);
      await settle(tester);
      expect(find.text('Turn off containment?'), findsOneWidget);
      await tester.tap(find.text('Turn off').last);
      await settle(tester);
      expect(_sets(harness), [false]);

      final open = find.byWidgetPredicate(
        (w) => w is Button && w.label == 'Open Settings',
      );
      expect(tester.widget<Button>(open).primary, isTrue);
      await tester.tap(open);
      await settle(tester);
      expect(harness.page.value, AppPage.settings);
      expect(find.text("Contain agents' commands"), findsWidgets);
      expect(
        harness.backend.sent.where((message) => message.hasReadAlerts()),
        isEmpty,
      );
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    for (final (notice, icon) in [
      (ContainmentNotice.CONTAINMENT_NOTICE_TURNED_ON, 'shield'),
      (ContainmentNotice.CONTAINMENT_NOTICE_ON, 'shield'),
      (ContainmentNotice.CONTAINMENT_NOTICE_NOT_HERE, 'shield-alert'),
      (ContainmentNotice.CONTAINMENT_NOTICE_GPG, 'shield-alert'),
    ]) {
      testWidgets('${notice.name}: its sender is a $icon', (tester) async {
        final harness = Harness(
          _workspace(alerts: [_notice(notice, title: 'About containment')]),
        );
        await harness.show(tester, size: const Size(1200, 900));
        await settle(tester);
        harness.page.value = AppPage.inbox;
        await pumpFrames(tester);
        expect(
          find.byWidgetPredicate(
            (w) => w is ExtensionGlyph && w.icon.startsWith('shield'),
          ),
          findsOneWidget,
        );
        expect(
          find.byWidgetPredicate((w) => w is ExtensionGlyph && w.icon == icon),
          findsOneWidget,
        );
      }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
    }

    testWidgets("on a phone: › at the row's end, Mark as read under the "
        'words, and a tap on it reads without opening', (tester) async {
      final harness = Harness(
        _workspace(
          alerts: [
            _notice(
              ContainmentNotice.CONTAINMENT_NOTICE_ON,
              title: "Agents' commands are contained",
            ),
          ],
        ),
      );
      await harness.show(tester, size: const Size(390, 844));
      await settle(tester);
      harness.page.value = AppPage.inbox;
      await pumpFrames(tester);
      final title = find.text("Agents' commands are contained");
      expect(title, findsOneWidget);
      expect(find.byType(Chevron), findsWidgets);
      final read = find.text('Mark as read');
      expect(
        tester.getTopLeft(read).dy,
        greaterThan(tester.getBottomLeft(title).dy),
      );
      await tester.tap(read);
      await settle(tester);
      expect(harness.page.value, AppPage.inbox);
      expect(
        [
          for (final message in harness.backend.sent)
            if (message.hasReadAlerts()) ...message.readAlerts.ids,
        ],
        ['a1'],
      );
    }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));
  });
}
