// Where an update ready waits: in the sidebar's foot, beside the version,
// where Claktory shows its own state, rather than along the top of the
// window; one Update shared by every place that offers it; the Claktory
// menu's Check for Updates…; and the Version row saying when it last
// checked and how often it does.

import 'dart:async';

import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/sidebar.dart' show Sidebar;
import 'package:factory_app/update.dart';
import 'package:factory_app/zoom.dart' show AppZoom;
import 'package:factory_app/focus_mode.dart' show focusModeOf, setFocusMode;
import 'package:factory_app/controls.dart' show showModal;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'focus_test.dart' show focusedOn;
import 'harness.dart';
import 'idle_compaction_test.dart' show reveal;

final _box = find.byKey(const ValueKey('update-foot-box'));

Finder _inBox(String text) =>
    find.descendant(of: _box, matching: find.text(text));

Workspace _offering({int working = 0}) {
  final workspace = focusedOn(
    'p1',
    version: '2026.11.18-1600',
    latest: '2026.11.18-1700',
  );
  for (final agent in workspace.agents.take(working)) {
    agent.status = AgentStatus.AGENT_STATUS_WORKING;
  }
  return workspace;
}

Future<Harness> _mac(WidgetTester tester, Workspace workspace) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final harness = Harness(workspace)
    ..appVersion = '2026.11.18-1700'
    ..bundlePath = '/Applications/Factory.app';
  await harness.show(tester, size: const Size(1200, 900));
  await settle(tester);
  return harness;
}

void main() {
  testWidgets('on a Mac the update waits in the sidebar\'s foot, with how '
      'many agents are working, and nothing along the top', (tester) async {
    await _mac(tester, _offering(working: 2));
    final box = tester.getRect(_box);
    final sidebar = tester.getRect(find.byType(Sidebar));
    expect(box.left, greaterThanOrEqualTo(sidebar.left));
    expect(box.right, lessThanOrEqualTo(sidebar.right));
    // Under the footer's buttons, over the version it replaces.
    expect(
      box.top,
      greaterThan(tester.getRect(find.bySemanticsLabel('Settings').last).top),
    );
    expect(
      box.bottom,
      lessThan(tester.getRect(find.textContaining('2026.11.18-1600')).top),
    );
    expect(
      find.descendant(
        of: _box,
        matching: find.textContaining('Claktory 2026.11.18-1700 is ready'),
      ),
      findsOneWidget,
    );
    expect(
      _inBox("2 agents are working. They'll carry on after the update."),
      findsOneWidget,
    );
    expect(find.textContaining('is ready.'), findsNothing);
  });

  testWidgets('nothing offered, no box', (tester) async {
    await _mac(
      tester,
      focusedOn('p1', version: '2026.11.18-1700', latest: '2026.11.18-1700'),
    );
    expect(_box, findsNothing);
  });

  testWidgets('Update in one place is under way in every place that offers '
      'it', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_offering())..appVersion = '2026.11.18-1700';
    await harness.show(
      tester,
      size: const Size(1100, 600),
      home: const Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [UpdateBanner(), UpdateFootBox()],
      ),
    );
    await settle(tester);
    expect(find.text('Update'), findsNWidgets(2));
    await tester.tap(_inBox('Update'));
    await tester.pump();
    expect(harness.last.hasInstallUpdate(), isTrue);
    expect(find.text('Updating…'), findsNWidgets(2));
    expect(find.text('Update'), findsNothing);
    // The Claktory restarting: back, and Update offered again.
    harness.backend.connected.value = false;
    harness.backend.connected.value = true;
    await tester.pump();
    expect(find.text('Update'), findsNWidgets(2));
  });

  testWidgets('a refused Update says why in every place', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_offering())..appVersion = '2026.11.18-1700';
    harness.backend.refuse = 'no release has been published';
    await harness.show(
      tester,
      size: const Size(1100, 600),
      home: const Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [UpdateBanner(), UpdateFootBox()],
      ),
    );
    await settle(tester);
    await tester.tap(find.text('Update').first);
    await settle(tester);
    expect(
      find.text("Couldn't update: no release has been published"),
      findsNWidgets(2),
    );
    expect(find.text('Try again'), findsNWidgets(2));
  });

  testWidgets('the Claktory menu\'s Check for Updates… checks and opens '
      'Settings at the Version row', (tester) async {
    final harness = await _mac(
      tester,
      focusedOn('', version: '2026.11.18-1700', latest: '2026.11.18-1700'),
    );
    await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
      AppZoom.menu.name,
      AppZoom.menu.codec.encodeMethodCall(const MethodCall('checkForUpdates')),
      (_) {},
    );
    await settle(tester);
    expect(
      harness.backend.sent.where((m) => m.hasCheckForUpdates()),
      hasLength(1),
    );
    expect(harness.page.value, AppPage.settings);
    // Settings went to the Version row.
    expect(find.text('Check for updates').hitTestable(), findsOneWidget);
    // Its glow, gone.
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets("the Claktory menu's Settings… opens Settings, leaving focus "
      'mode; never over a dialog', (tester) async {
    final harness = await _mac(
      tester,
      focusedOn('', version: '2026.11.18-1700', latest: '2026.11.18-1700'),
    );
    Future<void> settings() async {
      await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
        AppZoom.menu.name,
        AppZoom.menu.codec.encodeMethodCall(const MethodCall('openSettings')),
        (_) {},
      );
      await settle(tester);
    }

    setFocusMode(harness.backend, true);
    await settle(tester);
    await settings();
    expect(focusModeOf(harness.backend).value, isFalse);
    expect(harness.page.value, AppPage.settings);

    harness.page.value = AppPage.agent;
    await settle(tester);
    unawaited(
      showModal(
        tester.element(find.byType(Sidebar)),
        (context, close) => const Text('A dialog'),
      ),
    );
    await settle(tester);
    await settings();
    expect(harness.page.value, AppPage.agent);
  });

  testWidgets('the Version row says when it last checked, and how often it '
      'does', (tester) async {
    final workspace =
        focusedOn('', version: '2026.11.18-1700', latest: '2026.11.18-1700')
          ..os = 'macos'
          ..updateCheck = UpdateCheck(
            state: UpdateCheckState.UPDATE_CHECK_STATE_UP_TO_DATE,
            version: '2026.11.18-1700',
            checkedMs: Int64(
              DateTime.now()
                  .subtract(const Duration(minutes: 4))
                  .millisecondsSinceEpoch,
            ),
          );
    final harness = await _mac(tester, workspace);
    harness.page.value = AppPage.settings;
    await settle(tester);
    await reveal(tester, find.text('Check for updates'));
    expect(find.textContaining('Checked 4 min ago'), findsOneWidget);
    expect(
      find.text(
        'Claktory checks for updates every 15 minutes and when your Mac '
        'wakes.',
      ),
      findsOneWidget,
    );

    for (final os in ['linux', 'windows']) {
      await harness.apply(tester, workspace.deepCopy()..os = os);
      await settle(tester);
      expect(
        find.text('Claktory checks for updates every 15 minutes.'),
        findsOneWidget,
        reason: os,
      );
    }
  });

  testWidgets('back at the front after 15 minutes away, the Claktory is '
      'asked to check if its last check is as old; sooner, nothing', (
    tester,
  ) async {
    var now = DateTime(2026, 11, 28, 9);
    final harness = Harness(
      focusedOn('', version: '2026.11.18-1700', latest: '2026.11.18-1700'),
    );
    await harness.show(
      tester,
      home: UpdateCheckOnReturn(now: () => now, child: const SizedBox()),
    );
    await settle(tester);
    List<ClientMessage> checks() => [
      for (final message in harness.backend.sent)
        if (message.hasCheckForUpdates()) message,
    ];
    Future<void> away(Duration time) async {
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      now = now.add(time);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump();
    }

    await away(const Duration(minutes: 3));
    expect(checks(), isEmpty);
    await away(const Duration(minutes: 20));
    expect(checks(), hasLength(1));
    expect(checks().single.checkForUpdates.ifStale, isTrue);
  });

  testWidgets('back after 15 minutes while the Claktory is still '
      'reconnecting, it is asked once it connects, once; leaving again '
      'first keeps the long absence', (tester) async {
    var now = DateTime(2026, 11, 28, 9);
    final harness = Harness(
      focusedOn('', version: '2026.11.18-1700', latest: '2026.11.18-1700'),
    );
    await harness.show(
      tester,
      home: UpdateCheckOnReturn(now: () => now, child: const SizedBox()),
    );
    await settle(tester);
    List<ClientMessage> checks() => [
      for (final message in harness.backend.sent)
        if (message.hasCheckForUpdates()) message,
    ];
    void leave() {
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    }

    Future<void> back() async {
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump();
    }

    leave();
    harness.backend.connected.value = false;
    now = now.add(const Duration(minutes: 20));
    await back();
    expect(checks(), isEmpty);
    harness.backend.connected.value = true;
    await tester.pump();
    expect(checks(), hasLength(1));
    expect(checks().single.checkForUpdates.ifStale, isTrue);
    harness.backend.connected.value = false;
    harness.backend.connected.value = true;
    await tester.pump();
    expect(checks(), hasLength(1));

    leave();
    harness.backend.connected.value = false;
    now = now.add(const Duration(minutes: 20));
    await back();
    leave();
    now = now.add(const Duration(minutes: 1));
    harness.backend.connected.value = true;
    await tester.pump();
    expect(checks(), hasLength(1));
    await back();
    expect(checks(), hasLength(2));

    leave();
    harness.backend.connected.value = false;
    now = now.add(const Duration(minutes: 3));
    await back();
    harness.backend.connected.value = true;
    await tester.pump();
    expect(checks(), hasLength(2));
  });
}
