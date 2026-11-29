// Where an update ready waits: in the sidebar's foot, beside the version,
// where Claktory shows its own state, rather than along the top of the
// window; one Update shared by every place that offers it; the Claktory
// menu's Check for Updates…; and the Version row saying when it last
// checked and how often it does.

import 'dart:async';

import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/sidebar.dart' show Sidebar;
import 'package:factory_app/tell_rivet.dart' show TellRivet;
import 'package:factory_app/update.dart';
import 'package:factory_app/update_check.dart'
    show computerVersionText, lastUpdateText, updateSourceText, updatesFromHere;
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
    // What Update does to each thing, by name.
    expect(_inBox('Claktory on this Mac'), findsOneWidget);
    expect(
      _inBox(
        'Restarts. Rivet and 1 other are working and carry on after the '
        'update.',
      ),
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
    expect(
      find.textContaining('Updating to Claktory 2026.11.18-1700…'),
      findsNWidgets(2),
    );
    expect(find.text('Update'), findsNothing);
    // The Claktory restarting: back, and Update offered again.
    harness.backend.connected.value = false;
    harness.backend.connected.value = true;
    await tester.pump();
    expect(find.text('Update'), findsNWidgets(2));
  });

  testWidgets('Update, then the Claktory back on the new version: the box '
      'says so, with the app, until Close', (tester) async {
    final harness = await _mac(tester, _offering());
    await tester.tap(_inBox('Update'));
    await tester.pump();
    expect(_inBox('Restarting…'), findsOneWidget);
    await harness.apply(tester, _offering()..version = '2026.11.18-1700');
    await settle(tester);
    expect(
      find.descendant(
        of: _box,
        matching: find.textContaining(
          'Claktory on this Mac is now 2026.11.18-1700',
        ),
      ),
      findsOneWidget,
    );
    expect(_inBox('Is 2026.11.18-1700 too.'), findsOneWidget);
    expect(_inBox('Update'), findsNothing);
    await tester.tap(_inBox('Close'));
    await settle(tester);
    expect(_box, findsNothing);
  });

  testWidgets('updated from another device, the box says it was', (
    tester,
  ) async {
    final harness = await _mac(tester, _offering());
    await harness.apply(tester, _offering()..version = '2026.11.18-1700');
    await settle(tester);
    expect(
      find.descendant(
        of: _box,
        matching: find.textContaining(
          'Claktory on this Mac updated to 2026.11.18-1700',
        ),
      ),
      findsOneWidget,
    );
  });

  test("why it went back: the Claktory's reason, after what happened", () {
    expect(
      wentBackReason(
        "Claktory v0.1.32 didn't start, so you're still on v0.1.31. Port "
        '7420 was in use.',
      ),
      (keptStopping: false, reason: 'Port 7420 was in use.'),
    );
    expect(
      wentBackReason(
        "Claktory's backend kept stopping, so it went back to the one "
        'before. It stopped (exit status: 3).',
      ),
      (keptStopping: true, reason: 'It stopped (exit status: 3).'),
    );
    // Words it doesn't know are all reason.
    expect(wentBackReason('The disk is full.'), (
      keptStopping: false,
      reason: 'The disk is full.',
    ));
  });

  testWidgets('gone back, Ask Rivet to fix is the main button, Try again '
      'beside it', (tester) async {
    final workspace = _offering()
      ..updateError =
          "Claktory 2026.11.18-1700 kept stopping, so you're still on "
          '2026.11.18-1600. It stopped (exit status: 3).'
      ..agents.add(Agent(id: 'rivet', name: 'Rivet', modelAvailable: true));
    final harness = await _mac(tester, workspace);
    expect(
      _inBox(
        '2026.11.18-1700 kept stopping, so this Mac went back to the version '
        'before. Your agents keep working on 2026.11.18-1600.',
      ),
      findsOneWidget,
    );
    expect(
      tester
          .widget<TellRivet>(
            find.descendant(of: _box, matching: find.byType(TellRivet)),
          )
          .primary,
      isTrue,
    );
    await tester.tap(_inBox('Try again'));
    await settle(tester);
    expect(harness.last.hasInstallUpdate(), isTrue);
  });

  testWidgets('in a short window the box takes at most 40% of it, its rows '
      'scrolling, its title and Update in sight', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    // v0.2.0 starts a new line: every paired app is left behind.
    final workspace = focusedOn('p1', version: 'v0.1.9', latest: 'v0.2.0')
      ..remote = RemoteAccess(
        devices: [
          for (final name in ["Ana's iPhone", "Ana's iPad", 'Pixel', 'Tab'])
            PairedDevice(
              id: name,
              name: name,
              appVersion: 'v0.1.9',
              updateLeavesBehind: true,
            ),
        ],
      );
    final harness = Harness(workspace)..appVersion = 'v0.1.9';
    await harness.show(
      tester,
      size: const Size(300, 500),
      home: const Align(
        alignment: Alignment.bottomCenter,
        child: UpdateFootBox(),
      ),
    );
    await settle(tester);
    expect(tester.getSize(_box).height, lessThanOrEqualTo(500 * 0.4));
    expect(_inBox('Update').hitTestable(), findsOneWidget);
    expect(
      find
          .descendant(
            of: _box,
            matching: find.textContaining('Claktory v0.2.0 is ready'),
          )
          .hitTestable(),
      findsOneWidget,
    );
    expect(find.text('Tab'), findsOneWidget);
    expect(find.text('Tab').hitTestable(), findsNothing);
  });

  testWidgets('along the top, Update sits at the end of the words; in a '
      'narrow window, under them', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    for (final (width, under) in [(1100.0, false), (240.0, true)]) {
      final harness = Harness(_offering())..appVersion = '2026.11.18-1700';
      await harness.show(
        tester,
        size: Size(width, 400),
        home: const Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [UpdateBanner()],
        ),
      );
      await settle(tester);
      final title = tester.getRect(
        find.textContaining('Claktory 2026.11.18-1700 is ready'),
      );
      final update = tester.getRect(find.text('Update'));
      expect(update.top >= title.bottom, under, reason: '$width');
    }
  });

  group('computers agents work on', () {
    Computer computer(
      String name, {
      String version = '2026.11.18-1600',
      bool updatesItself = false,
      String updateCommand = '',
      String updatingTo = '',
    }) => Computer(
      id: name,
      name: name,
      state: ComputerState.COMPUTER_STATE_CONNECTED,
      version: version,
      updatesItself: updatesItself,
      updateCommand: updateCommand,
      updatingTo: updatingTo,
    );

    Workspace withComputers() => _offering()
      ..computers.addAll([
        computer('build-box'),
        computer('gpu-box', updatesItself: true),
        // Not connected since Claktory started: its version isn't known.
        computer('new-box', version: ''),
      ]);

    testWidgets('the box says how each gets the update, before and through '
        'it, and after, which still needs its line run', (tester) async {
      final harness = await _mac(tester, withComputers());
      const needsLine =
          'Needs one line run there afterwards. Its agents keep working '
          'meanwhile.';
      expect(_inBox('build-box'), findsOneWidget);
      expect(_inBox(needsLine), findsOneWidget);
      expect(_inBox('Updates by itself afterwards.'), findsOneWidget);
      expect(_inBox('new-box'), findsNothing);

      // Every row stays while it runs.
      await tester.tap(_inBox('Update'));
      await tester.pump();
      expect(_inBox('Restarting…'), findsOneWidget);
      expect(_inBox(needsLine), findsOneWidget);
      expect(_inBox('Updates by itself afterwards.'), findsOneWidget);

      await harness.apply(
        tester,
        withComputers()
          ..version = '2026.11.18-1700'
          ..computers[0].updateCommand = 'bash -c "…" -- --worker'
          ..computers[1].version = '2026.11.18-1700',
      );
      await settle(tester);
      expect(
        _inBox(
          'Run one line there to update it. Its agents keep working '
          'meanwhile.',
        ),
        findsOneWidget,
      );
      expect(_inBox('Updated itself.'), findsOneWidget);
      await tester.tap(_inBox('Show the line…'));
      await settle(tester);
      expect(harness.backend.settingsSection.value, 'computers');
    });

    test('Settings → Version says what each runs, and how it updates', () {
      String text(Computer computer) =>
          computerVersionText(computer, '2026.11.18-1700');
      expect(
        text(computer('a', updateCommand: 'line')),
        '2026.11.18-1600 · needs one line run there to update. Its agents '
        'keep working meanwhile.',
      );
      expect(
        text(computer('b', updatesItself: true)),
        "2026.11.18-1600 · updates by itself when it's next online",
      );
      expect(
        text(computer('c', updatesItself: true, updatingTo: '2026.11.18-1700')),
        '2026.11.18-1600 · updating to 2026.11.18-1700',
      );
      expect(
        text(computer('d', version: '2026.11.18-1700', updatesItself: true)),
        '2026.11.18-1700 · updates by itself',
      );
      expect(text(computer('e', version: '')), 'Connected');
    });
  });

  group('the Claktory records its updates', () {
    UpdateRecord record({
      String by = "Ana's iPhone",
      String byDevice = 'ana',
      int startedAgo = 60,
      bool done = true,
    }) {
      final now = DateTime.now().millisecondsSinceEpoch;
      return UpdateRecord(
        from: '2026.11.18-1600',
        to: '2026.11.18-1700',
        by: by,
        byDeviceId: byDevice,
        startedMs: Int64(now - startedAgo * 1000),
        doneMs: Int64(done ? now - 5000 : 0),
      );
    }

    testWidgets('restarting for an update pressed on another device, the '
        'box shows it under way here too', (tester) async {
      await _mac(
        tester,
        _offering()
          ..updateRestart = UpdateRestart(
            from: '2026.11.18-1600',
            to: '2026.11.18-1700',
            by: "Ana's iPhone",
          ),
      );
      expect(
        find.descendant(
          of: _box,
          matching: find.textContaining(
            'Updating to Claktory 2026.11.18-1700…',
          ),
        ),
        findsOneWidget,
      );
      expect(_inBox('Restarting…'), findsOneWidget);
      expect(_inBox('Update'), findsNothing);
    });

    testWidgets('this app opened again by the update it pressed: done, '
        'until Close', (tester) async {
      final workspace = _offering()
        ..version = '2026.11.18-1700'
        ..lastUpdate = record(by: 'Studio', byDevice: '');
      await _mac(tester, workspace);
      expect(
        find.descendant(
          of: _box,
          matching: find.textContaining(
            'Claktory on this Mac is now 2026.11.18-1700',
          ),
        ),
        findsOneWidget,
      );
      await tester.tap(_inBox('Close'));
      await settle(tester);
      expect(_box, findsNothing);
    });

    testWidgets('an update long before this app opened is no news', (
      tester,
    ) async {
      await _mac(
        tester,
        _offering()
          ..version = '2026.11.18-1700'
          ..lastUpdate = record(startedAgo: 3600),
      );
      expect(_box, findsNothing);
    });

    testWidgets('updated from a phone, this Mac app is next, with Update', (
      tester,
    ) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(_offering())
        ..appVersion = '2026.11.18-1600'
        ..bundlePath = '/Applications/Factory.app';
      await harness.show(tester, size: const Size(1200, 900));
      await settle(tester);
      await harness.apply(
        tester,
        _offering()
          ..version = '2026.11.18-1700'
          ..latestBackend = '2026.11.18-1700'
          ..lastUpdate = record(),
      );
      await settle(tester);
      expect(
        find.descendant(
          of: _box,
          matching: find.textContaining(
            "Claktory on this Mac was updated from Ana's iPhone. This app is "
            'next.',
          ),
        ),
        findsOneWidget,
      );
      await tester.tap(_inBox('Update'));
      await settle(tester);
      expect(harness.last.installUpdate.appPath, '/Applications/Factory.app');
      await tester.pump(updateCloseNotice);
    });

    test('Settings → Version says the last update, and where updates come '
        'from', () {
      final now = DateTime.now();
      expect(
        lastUpdateText(Workspace(lastUpdate: record()), now),
        "Updated to 2026.11.18-1700 by Ana's iPhone, just now.",
      );
      expect(
        lastUpdateText(Workspace(lastUpdate: record(done: false)), now),
        isNull,
      );
      expect(
        updateSourceText(
          Workspace(updateSource: UpdateSource.UPDATE_SOURCE_ENVIRONMENT),
          'Claktory on Studio',
          'Studio',
        ),
        'Claktory on Studio is updated where it runs, not from here.',
      );
      expect(
        updateSourceText(
          Workspace(updateSource: UpdateSource.UPDATE_SOURCE_THIS_COMPUTER),
          'Claktory on Studio',
          'Studio',
        ),
        'Claktory on Studio updates only to versions built on Studio.',
      );
      expect(
        updatesFromHere(
          Workspace(updateSource: UpdateSource.UPDATE_SOURCE_ENVIRONMENT),
        ),
        isFalse,
      );
      expect(
        updatesFromHere(
          Workspace(updateSource: UpdateSource.UPDATE_SOURCE_THIS_COMPUTER),
        ),
        isTrue,
      );
    });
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
