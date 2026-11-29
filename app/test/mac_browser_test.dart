// Claktory's browser on the Mac itself: Settings → Claktory's browser's
// Run on this Mac in each state, on the Mac and elsewhere; the guide
// beside System Settings while macOS waits; and Needs you's one-time
// offer.
import 'package:clock/clock.dart';
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/errands/browser_settings.dart';
import 'package:factory_app/errands/mac_browser.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/tell_rivet.dart' show TellRivet;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace(MacBrowser mac) => Workspace(
  agents: [
    Agent(id: 'rivet', name: 'Rivet', color: 'blue', modelAvailable: true),
    Agent(id: 'june', name: 'June', color: 'pink', modelAvailable: true),
  ],
  agentBrowser: AgentBrowser(
    state: AgentBrowserState.AGENT_BROWSER_STATE_OFF,
    chromeVersion: '142.0.7444.59',
  ),
  macBrowser: mac,
  selectedAgentId: 'rivet',
);

MacBrowser _mac(
  MacBrowserState state, {
  MacBrowserProblem problem = MacBrowserProblem.MAC_BROWSER_PROBLEM_UNSPECIFIED,
}) => MacBrowser(state: state, problem: problem, macName: "Matt's Mac Studio");

/// Settings → Claktory's browser, alone; on the Mac Claktory runs on
/// unless [here] is false.
Future<Harness> _settings(
  WidgetTester tester,
  MacBrowser mac, {
  bool here = true,
}) async {
  final harness = Harness(_workspace(mac), localBackend: here);
  await harness.show(
    tester,
    size: const Size(900, 1200),
    home: ListenableBuilder(
      listenable: harness.backend.workspace,
      builder: (context, _) => SingleChildScrollView(
        child: AgentBrowserSettings(
          workspace: harness.backend.workspace.workspace,
        ),
      ),
    ),
  );
  await settle(tester);
  return harness;
}

Button _button(WidgetTester tester, String label) => tester.widget<Button>(
  find.byWidgetPredicate((w) => w is Button && w.label == label),
);

Future<void> _tap(WidgetTester tester, String label) async {
  await tester.ensureVisible(find.text(label).last);
  await tester.tap(find.text(label).last);
  await settle(tester);
}

void main() {
  test('words: how long is left, and what Remove left', () {
    expect(macBrowserSettingUp(0), 'Setting up');
    expect(macBrowserSettingUp(40), 'Setting up · less than a minute left');
    expect(macBrowserSettingUp(130), 'Setting up · about 2 min left');
    expect(macBrowserLeft(['hidden_user']), 'the hidden user');
    expect(
      macBrowserLeft(['hidden_user', 'chrome', 'background_item']),
      'the hidden user, Chrome and Claktory Browser in System Settings',
    );
    expect(macBrowserChromeVersion('143.0.7499.40'), '143.0.7499');
  });

  group('not set up', () {
    testWidgets('on the Mac: why, what it adds, and Set up… with the '
        'password line', (tester) async {
      final harness = await _settings(
        tester,
        _mac(MacBrowserState.MAC_BROWSER_STATE_NOT_SET_UP),
      );
      expect(find.text('Run on this Mac'), findsOneWidget);
      expect(find.text('Not set up'), findsOneWidget);
      expect(find.text(macBrowserWhy), findsOneWidget);
      for (final line in macBrowserAdds) {
        expect(find.text(line), findsOneWidget);
      }
      expect(find.text(macBrowserWithout), findsOneWidget);
      expect(find.text(macBrowserPassword), findsOneWidget);
      expect(_button(tester, 'Set up…').primary, isTrue);
      await _tap(tester, 'Set up…');
      expect(harness.last.hasSetUpMacBrowser(), isTrue);
    });

    testWidgets('elsewhere: the Mac by name, and that it finishes there', (
      tester,
    ) async {
      await _settings(
        tester,
        _mac(MacBrowserState.MAC_BROWSER_STATE_NOT_SET_UP),
        here: false,
      );
      expect(find.text("Run on Matt's Mac Studio"), findsOneWidget);
      expect(
        find.text(
          "You finish on Matt's Mac Studio, with its password or Touch ID.",
        ),
        findsOneWidget,
      );
      expect(find.text(macBrowserPassword), findsNothing);
    });

    testWidgets('after Remove: what it reports gone, or what it left and '
        'why with Tell Rivet', (tester) async {
      final mac = _mac(MacBrowserState.MAC_BROWSER_STATE_NOT_SET_UP)
        ..removed = MacBrowserRemoved(removedMs: Int64(1));
      final harness = await _settings(tester, mac);
      expect(
        find.text(
          'Removed. The hidden user, network rules and Chrome are gone.',
        ),
        findsOneWidget,
      );
      expect(find.text(macBrowserWhy), findsNothing);
      expect(find.byType(TellRivet), findsNothing);
      expect(find.text('Set up…'), findsOneWidget);
      harness.backend.workspace.apply(
        _workspace(
          mac.deepCopy()
            ..removed = MacBrowserRemoved(
              removedMs: Int64(1),
              left: ['hidden_user'],
              leftReason: 'a process of it was still running',
            ),
        ),
      );
      await settle(tester);
      expect(
        find.text(
          'Removed, except the hidden user: a process of it was still '
          'running.',
        ),
        findsOneWidget,
      );
      expect(find.byType(TellRivet), findsOneWidget);
    });
  });

  group('waiting for System Settings', () {
    testWidgets('on the Mac: what to turn on, Open System Settings, and '
        'Cancel', (tester) async {
      final calls = <String>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        const MethodChannel('claktory/mac-browser-guide'),
        (call) async {
          calls.add(call.method);
          return null;
        },
      );
      final harness = await _settings(
        tester,
        _mac(MacBrowserState.MAC_BROWSER_STATE_WAITING_FOR_APPROVAL),
      );
      expect(find.text(macBrowserGuideWaiting), findsOneWidget);
      expect(find.text(macBrowserGuideBody), findsOneWidget);
      await _tap(tester, 'Open System Settings');
      expect(calls, ['openSystemSettings']);
      await _tap(tester, 'Cancel');
      expect(harness.last.hasCancelMacBrowserSetup(), isTrue);
    });

    testWidgets('elsewhere: finish on the Mac, waiting for it, and Cancel '
        'setup', (tester) async {
      final harness = await _settings(
        tester,
        _mac(MacBrowserState.MAC_BROWSER_STATE_WAITING_FOR_APPROVAL),
        here: false,
      );
      expect(find.text("Finish on Matt's Mac Studio"), findsOneWidget);
      expect(find.text(macBrowserFinishBody), findsOneWidget);
      expect(find.text("Waiting for Matt's Mac Studio…"), findsOneWidget);
      expect(find.text('Open System Settings'), findsNothing);
      await _tap(tester, 'Cancel setup');
      expect(harness.last.hasCancelMacBrowserSetup(), isTrue);
    });
  });

  testWidgets('setting up: the steps, done, under way and to come, '
      "Chrome's download with its bar, and Cancel", (tester) async {
    final semantics = tester.ensureSemantics();
    final harness = await _settings(
      tester,
      _mac(MacBrowserState.MAC_BROWSER_STATE_SETTING_UP)
        ..step = MacBrowserStep.MAC_BROWSER_STEP_CHROME
        ..chromeBytes = Int64(120000000)
        ..chromeTotal = Int64(210000000)
        ..secondsLeft = 125,
    );
    expect(find.text('Setting up · about 2 min left'), findsOneWidget);
    expect(
      find.bySemanticsLabel('Turned on in System Settings, done'),
      findsOneWidget,
    );
    expect(
      find.bySemanticsLabel('Hidden user and network rules, done'),
      findsOneWidget,
    );
    expect(
      find.bySemanticsLabel('Chrome · 120 of 210 MB, under way'),
      findsOneWidget,
    );
    expect(find.bySemanticsLabel('Safety test, to come'), findsOneWidget);
    expect(
      find.byWidgetPredicate(
        (w) =>
            w is FractionallySizedBox &&
            (w.widthFactor! - 120 / 210).abs() < 1e-9,
      ),
      findsOneWidget,
    );
    expect(find.text(macBrowserCarriesOn), findsOneWidget);
    await _tap(tester, 'Cancel');
    expect(harness.last.hasCancelMacBrowserSetup(), isTrue);
    semantics.dispose();
  });

  testWidgets('ready: on and when it was tested, its facts, and Remove… '
      'asking once', (tester) async {
    final harness = await _settings(
      tester,
      _mac(MacBrowserState.MAC_BROWSER_STATE_READY)
        ..testedMs = Int64(
          clock
              .now()
              .subtract(const Duration(minutes: 2))
              .millisecondsSinceEpoch,
        )
        ..graphics = 'Apple M2 Ultra'
        ..chromeVersion = '143.0.7499.40'
        ..chromeCurrent = true,
    );
    expect(find.text('On · tested 2 min ago'), findsOneWidget);
    expect(find.text('A Mac with Apple M2 Ultra graphics'), findsOneWidget);
    expect(find.text('143.0.7499 · up to date'), findsOneWidget);
    expect(find.text('Out of its reach · tested'), findsOneWidget);
    expect(find.text('Tested again every time it starts.'), findsOneWidget);
    final before = harness.backend.sent.length;
    await _tap(tester, 'Remove…');
    expect(find.text(macBrowserRemoveTitle), findsOneWidget);
    expect(find.text(macBrowserRemoveBody), findsOneWidget);
    await _tap(tester, 'Cancel');
    expect(harness.backend.sent.length, before);
    await _tap(tester, 'Remove…');
    await _tap(tester, 'Remove');
    expect(harness.last.hasRemoveMacBrowser(), isTrue);
  });

  group('when it can’t run', () {
    testWidgets('the safety test: plainly, with Tell Rivet, Remove… and '
        'Test again', (tester) async {
      final harness = await _settings(
        tester,
        _mac(
          MacBrowserState.MAC_BROWSER_STATE_FAILED,
          problem: MacBrowserProblem.MAC_BROWSER_PROBLEM_NETWORK,
        )..detail = 'pf: reached 192.168.1.1:80',
      );
      expect(
        find.text(
          "Not running: it couldn't be kept away from the other devices on "
          'your network. Agents can still use the browser.',
        ),
        findsOneWidget,
      );
      expect(find.byType(TellRivet), findsOneWidget);
      expect(
        tester.widget<TellRivet>(find.byType(TellRivet)).error,
        contains('pf: reached 192.168.1.1:80'),
      );
      expect(find.text('Remove…'), findsOneWidget);
      expect(_button(tester, 'Test again').primary, isTrue);
      await _tap(tester, 'Test again');
      expect(harness.last.hasTestMacBrowserAgain(), isTrue);
    });

    testWidgets("the download: Cancel and Try again, nothing for Rivet", (
      tester,
    ) async {
      final harness = await _settings(
        tester,
        _mac(
          MacBrowserState.MAC_BROWSER_STATE_FAILED,
          problem: MacBrowserProblem.MAC_BROWSER_PROBLEM_DOWNLOAD,
        ),
      );
      expect(
        find.text(
          "Couldn't download Chrome. Check your connection and try again.",
        ),
        findsOneWidget,
      );
      expect(find.byType(TellRivet), findsNothing);
      await _tap(tester, 'Try again');
      expect(harness.last.hasSetUpMacBrowser(), isTrue);
      await _tap(tester, 'Cancel');
      expect(harness.last.hasCancelMacBrowserSetup(), isTrue);
    });

    testWidgets('a managed Mac: only Remove, to tidy up', (tester) async {
      await _settings(
        tester,
        _mac(
          MacBrowserState.MAC_BROWSER_STATE_FAILED,
          problem: MacBrowserProblem.MAC_BROWSER_PROBLEM_MANAGED,
        ),
      );
      expect(
        find.text(
          "Your organization manages this Mac and doesn't allow this setup.",
        ),
        findsOneWidget,
      );
      expect(find.text('Remove'), findsOneWidget);
      expect(find.text('Try again'), findsNothing);
      expect(find.text('Test again'), findsNothing);
      expect(find.byType(TellRivet), findsNothing);
    });

    testWidgets('turned off in System Settings: Turn on again… sets it up '
        'again', (tester) async {
      final harness = await _settings(
        tester,
        _mac(MacBrowserState.MAC_BROWSER_STATE_TURNED_OFF),
      );
      expect(
        find.text(
          'Turned off in System Settings. Agents can still use the browser.',
        ),
        findsOneWidget,
      );
      await _tap(tester, 'Turn on again…');
      expect(harness.last.hasSetUpMacBrowser(), isTrue);
    });
  });

  group('the guide beside System Settings', () {
    late List<MethodCall> calls;

    Future<Harness> app(WidgetTester tester, {bool here = true}) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      calls = [];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        const MethodChannel('claktory/mac-browser-guide'),
        (call) async {
          calls.add(call);
          return null;
        },
      );
      final harness = Harness(
        _workspace(_mac(MacBrowserState.MAC_BROWSER_STATE_NOT_SET_UP)),
        localBackend: here,
      );
      await harness.show(tester);
      await settle(tester);
      return harness;
    }

    void waiting(Harness harness, Duration ago) =>
        harness.backend.workspace.apply(
          _workspace(
            _mac(MacBrowserState.MAC_BROWSER_STATE_WAITING_FOR_APPROVAL)
              ..sinceMs = Int64(
                clock.now().subtract(ago).millisecondsSinceEpoch,
              ),
          ),
        );

    testWidgets('a fresh wait shows it once; allowed, it closes, and the '
        'window comes back at the section', (tester) async {
      final harness = await app(tester);
      waiting(harness, Duration.zero);
      await settle(tester);
      final show = calls.single;
      expect(show.method, 'show');
      expect(show.arguments, containsPair('title', macBrowserGuideTitle));
      expect(show.arguments, containsPair('body', macBrowserGuideBody));
      expect(show.arguments, containsPair('waiting', macBrowserGuideWaiting));
      // The same wait again changes nothing.
      harness.backend.workspace.apply(
        harness.backend.workspace.workspace.deepCopy(),
      );
      await settle(tester);
      expect(calls, hasLength(1));
      harness.backend.workspace.apply(
        _workspace(_mac(MacBrowserState.MAC_BROWSER_STATE_SETTING_UP)),
      );
      await settle(tester);
      expect(
        [for (final call in calls.skip(1)) call.method],
        ['close', 'front'],
      );
      expect(harness.backend.settingsSection.value, contains(macBrowserAnchor));
    });

    testWidgets('cancelled, it closes and nothing comes forward', (
      tester,
    ) async {
      final harness = await app(tester);
      waiting(harness, Duration.zero);
      await settle(tester);
      harness.backend.workspace.apply(
        _workspace(_mac(MacBrowserState.MAC_BROWSER_STATE_NOT_SET_UP)),
      );
      await settle(tester);
      expect([for (final call in calls) call.method], ['show', 'close']);
    });

    testWidgets("its Cancel cancels the setup", (tester) async {
      final harness = await app(tester);
      waiting(harness, Duration.zero);
      await settle(tester);
      await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
        'claktory/mac-browser-guide',
        const StandardMethodCodec().encodeMethodCall(
          const MethodCall('cancel'),
        ),
        (_) {},
      );
      await settle(tester);
      expect(harness.last.hasCancelMacBrowserSetup(), isTrue);
    });

    testWidgets('a wait left from long ago opens nothing by itself, nor '
        'does one on another device', (tester) async {
      final harness = await app(tester);
      waiting(harness, const Duration(hours: 2));
      await settle(tester);
      expect(calls, isEmpty);
    });

    testWidgets('nor on a device that isn\'t the Mac', (tester) async {
      final harness = await app(tester, here: false);
      waiting(harness, Duration.zero);
      await settle(tester);
      expect(calls, isEmpty);
    });
  });

  group("Needs you's offer", () {
    Future<Harness> offer(WidgetTester tester, {bool here = true}) async {
      final harness = Harness(
        _workspace(
          _mac(MacBrowserState.MAC_BROWSER_STATE_NOT_SET_UP)
            ..offer = true
            ..offerAgentId = 'june',
        ),
        localBackend: here,
      );
      await harness.show(
        tester,
        size: const Size(900, 700),
        home: const Align(
          alignment: Alignment.topLeft,
          child: SizedBox(width: 480, child: MacBrowserOfferCard()),
        ),
      );
      await settle(tester);
      return harness;
    }

    testWidgets('its words, on the Mac and elsewhere', (tester) async {
      final harness = await offer(tester);
      final workspace = harness.backend.workspace.workspace;
      expect(
        macBrowserOfferTitle(harness.backend),
        "Let Claktory's browser run on this Mac?",
      );
      expect(
        macBrowserOfferBody(workspace, workspace.macBrowser),
        "June is starting Claktory's browser for the first time. Sites "
        'block your agents less often. It adds a hidden user, network rules '
        'and its own Chrome, and Remove takes them away.',
      );
      expect(find.textContaining('You finish on'), findsNothing);
    });

    testWidgets('elsewhere it says the Mac finishes it', (tester) async {
      final harness = await offer(tester, here: false);
      expect(
        macBrowserOfferTitle(harness.backend),
        "Let Claktory's browser run on your Mac?",
      );
      expect(
        find.text(
          "You finish on Matt's Mac Studio, with its password or Touch ID.",
        ),
        findsOneWidget,
      );
    });

    testWidgets('Not now dismisses it for good', (tester) async {
      final harness = await offer(tester);
      expect(_button(tester, 'Not now').filled, isTrue);
      await _tap(tester, 'Not now');
      expect(harness.last.hasDismissMacBrowserOffer(), isTrue);
    });

    testWidgets('Set up… sets it up and shows the section; What it adds '
        'shows it alone', (tester) async {
      final harness = await offer(tester);
      await _tap(tester, 'What it adds');
      expect(
        harness.backend.sent.where((m) => m.hasSetUpMacBrowser()),
        isEmpty,
      );
      expect(harness.backend.settingsSection.value, contains(macBrowserAnchor));
      harness.backend.settingsSection.value = '';
      expect(_button(tester, 'Set up…').primary, isTrue);
      await _tap(tester, 'Set up…');
      expect(
        harness.backend.sent.where((m) => m.hasSetUpMacBrowser()),
        hasLength(1),
      );
      expect(harness.backend.settingsSection.value, contains(macBrowserAnchor));
    });
  });
}
