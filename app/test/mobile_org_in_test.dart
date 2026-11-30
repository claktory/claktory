// A phone let into an organization that gives its person no Claktory yet.
// With nothing else on the phone, the organization's page is where the app
// starts: Menu and its name along the top, You're in (or its waiting page)
// whole at every size, Menu listing it and Add a Claktory, and Android's
// Back leaving the app, never showing Connect. With a Claktory of its own,
// the organization is a faint tile in the drawer's rail and a row in the
// list of Claktories, each opening You're in. With SHOTS set, PNGs:
//   SHOTS=/tmp/in flutter test test/mobile_org_in_test.dart
import 'dart:async';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/android/window_back_host.dart';
import 'package:factory_app/backend.dart' show Backend;
import 'package:factory_app/connections.dart';
import 'package:factory_app/drafts.dart';
import 'package:factory_app/main.dart';
import 'package:factory_app/mobile/device.dart';
import 'package:factory_app/mobile/org_home.dart' show PhoneOrgHome;
import 'package:factory_app/mobile/platform_policy.dart';
import 'package:factory_app/org/enroll.dart';
import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/join_view.dart' show deviceEnrollment;
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/phone.dart' show PairScreen, phoneOrgEnrollment;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/rail.dart';
import 'package:factory_app/scanner.dart' show CameraAccess;
import 'package:factory_app/scope.dart';
import 'package:factory_app/shell.dart';
import 'package:factory_app/update.dart';
import 'package:factory_app/zoom.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart' show OffsetLayer;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'android/support/channel_fakes.dart';
import 'harness.dart';
import 'phone_sizes_test.dart' show loadGeist;

const _org = 'QUNNRV9PUkdBTklaQVRJT05fS0VZX19fX19fX19fX18';

/// The organization's Claktory, never answering: the waiting page keeps
/// asking.
class _NoLink implements OrgLink {
  @override
  String newDeviceKey() => 'key';

  @override
  String endpointHex(String deviceKey) => 'endpoint-of-$deviceKey';

  @override
  Future<String> request({
    required LinkAnswer answer,
    required String deviceKey,
    required String method,
    required String body,
    String? ticket,
    String? pass,
  }) => Completer<String>().future;

  @override
  bool passHolds(String pass, String org, String deviceKey) => true;
}
const _noneYet = 'Acme (acme.claktory.com) · No Claktory yet';
const _se = Size(375, 667);
const _proMax = Size(440, 956);
const _ax5 = 3.1;

const _studio = RemoteFactory(
  code: 'factory://studio',
  host: '192.168.1.20',
  port: 7420,
  token: 't',
  fingerprint: 'ff',
  name: 'Studio',
  endpointId: 'cccc',
);

OrgIdentity _acme({bool waiting = false}) => OrgIdentity(
  answer: LinkAnswer(
    link: Uri.parse('https://acme.claktory.com'),
    name: 'Acme',
    org: _org,
    enroll: 'e' * 64,
    relays: const ['https://relay.acme.example/'],
  ),
  email: 'ana@acme.com',
  deviceKey: '7' * 64,
  pass: waiting ? '' : 'the pass',
);

Finder _labeled(String label) => find.byWidgetPredicate(
  (w) => w is Semantics && w.properties.label == label,
);

Future<void> _shot(WidgetTester tester, String name) async {
  final folder = Platform.environment['SHOTS'];
  if (folder == null) return;
  final boundary = tester.binding.renderViews.first;
  final layer = boundary.debugLayer! as OffsetLayer;
  final image = await tester.runAsync(
    () => layer.toImage(Offset.zero & boundary.size, pixelRatio: 1),
  );
  final bytes = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.png),
  );
  await tester.runAsync(
    () => File(
      '$folder/$name.png',
    ).writeAsBytes(bytes!.buffer.asUint8List(), flush: true),
  );
}

Future<OrgIdentities> _orgs(WidgetTester tester, {bool waiting = false}) async {
  final orgs = OrgIdentities(
    MemoryOrgIdentityStore(),
    reach: (identity) async =>
        const OrgPlaces(serial: 1, person: 'ana@acme.com', places: []),
  );
  await tester.runAsync(() => orgs.keep(_acme(waiting: waiting)));
  return orgs;
}

Backend _open(RemoteFactory? target) {
  final backend = RecordingBackend(localBackend: false)..connectTo(target);
  if (target == null) return backend;
  backend.workspace.apply(
    Workspace(
      settings: Settings(userName: 'Ana', name: target.name),
      agents: [
        Agent(id: 'rivet', name: 'Rivet', role: 'Admin', modelAvailable: true),
      ],
      selectedAgentId: 'rivet',
    ),
  );
  return backend;
}

Future<Connections> _show(
  WidgetTester tester, {
  Size size = _se,
  double text = 1,
  bool studio = false,
  bool waiting = false,
}) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  debugDeviceCapabilities = const DeviceCapabilities(idiom: Idiom.phone);
  phoneOrgEnrollment = (identities) async => Enrollment(
    link: _NoLink(),
    identities: identities,
    deviceName: "Ana's iPhone",
    platform: 'ios',
  );
  addTearDown(() {
    debugDefaultTargetPlatformOverride = null;
    debugDeviceCapabilities = null;
    phoneOrgEnrollment = deviceEnrollment;
  });
  await tester.runAsync(loadGeist);
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  tester.view.padding = const FakeViewPadding(top: 47, bottom: 34);
  tester.platformDispatcher.textScaleFactorTestValue = text;
  addTearDown(tester.view.reset);
  addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
  final orgs = await _orgs(tester, waiting: waiting);
  final connections = Connections(
    MemoryConnectionStorage(),
    null,
    null,
    null,
    null,
    orgs,
  )..askStatus = (_) async => null;
  if (studio) connections.add(_studio);
  await tester.pumpWidget(
    FactoryApp(
      drafts: DeviceDrafts(MemoryDraftStorage()),
      connections: connections,
      open: _open,
      localBackend: false,
    ),
  );
  await pumpFrames(tester);
  return connections;
}

/// [title] and the page's Remove both on screen as it opens, without
/// scrolling.
void _inSight(WidgetTester tester, Size size, String title) {
  final screen = Offset.zero & size;
  final at = tester.getRect(find.text(title));
  expect(screen.contains(at.topLeft), isTrue, reason: title);
  expect(screen.contains(at.bottomRight), isTrue, reason: title);
  final remove = find.text('Remove from this iPhone…');
  final foot = tester.getRect(remove);
  expect(screen.contains(foot.topLeft), isTrue);
  expect(screen.contains(foot.bottomRight), isTrue);
  expect(remove.hitTestable(), findsOneWidget);
}

void main() {
  for (final (name, size, text) in [
    ('se', _se, 1.0),
    ('promax', _proMax, 1.0),
    ('se-ax5', _se, _ax5),
  ]) {
    testWidgets("$name: with only Acme, You're in Acme is the first page, "
        'Menu at its top and no Back', (tester) async {
      await _show(tester, size: size, text: text);
      expect(find.byType(PhoneOrgHome), findsOneWidget);
      expect(find.text("You're in Acme"), findsOneWidget);
      expect(
        find.text(
          'An admin at Acme will give you a Claktory to work in. It opens '
          "here once it's ready. You can leave Claktory meanwhile.",
        ),
        findsOneWidget,
      );
      expect(find.text('Connect to your Claktory'), findsNothing);
      expect(find.bySemanticsLabel('Back'), findsNothing);
      final menu = find.bySemanticsLabel('Menu');
      expect(menu.hitTestable(), findsOneWidget);
      final at = tester.getRect(menu);
      expect(at.left, lessThan(size.width / 2));
      expect(at.height, greaterThanOrEqualTo(44));
      await _shot(tester, 'org-only-$name');
      expect(tester.takeException(), isNull);
      _inSight(tester, size, "You're in Acme");
      await tester.pumpWidget(const SizedBox());
    });
  }

  testWidgets('waiting to be allowed, with only Acme: its waiting page is the '
      'first page, Menu at its top', (tester) async {
    await _show(tester, waiting: true);
    expect(find.byType(PhoneOrgHome), findsOneWidget);
    expect(find.text('Waiting for Acme to allow this iPhone'), findsOneWidget);
    expect(find.bySemanticsLabel('Back'), findsNothing);
    expect(find.bySemanticsLabel('Menu').hitTestable(), findsOneWidget);
    await _shot(tester, 'org-only-waiting-se');
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('Menu lists Acme and Add a Claktory; Add a Claktory opens the '
      "first screen, whose Back comes back to You're in", (tester) async {
    await _show(tester);
    await tester.tap(find.bySemanticsLabel('Menu'));
    await pumpFrames(tester);
    expect(find.text('Claktories'), findsOneWidget);
    expect(find.text('No Claktory yet'), findsOneWidget);
    await _shot(tester, 'org-only-menu-se');
    await tester.tap(find.text('Add a Claktory'));
    await pumpFrames(tester);
    expect(find.byType(PhoneOrgHome), findsNothing);
    expect(find.text('Connect to your Claktory'), findsOneWidget);
    await tester.tap(find.bySemanticsLabel('Back'));
    await pumpFrames(tester);
    expect(find.text("You're in Acme"), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('with a Claktory of its own, Acme is a faint tile in the '
      "drawer's rail and a row in the list, each opening You're in Acme", (
    tester,
  ) async {
    final connections = await _show(tester, studio: true);
    expect(find.byType(PhoneOrgHome), findsNothing);
    await tester.tap(find.bySemanticsLabel('Menu'));
    await pumpFrames(tester);
    final tile = _labeled(_noneYet).hitTestable();
    expect(tile, findsOneWidget);
    await _shot(tester, 'org-in-rail-se');
    await tester.tap(tile);
    await pumpFrames(tester);
    expect(find.text("You're in Acme"), findsOneWidget);
    await _shot(tester, 'org-in-page-se');
    _inSight(tester, _se, "You're in Acme");
    expect(connections.current?.name, 'Studio');
    // Back to the Claktory it came from, then its list's row.
    await tester.tap(find.text('Studio'));
    await pumpFrames(tester);
    expect(find.text("You're in Acme"), findsNothing);
    await tester.pumpWidget(const SizedBox());
  });

  group('Android', () {
    var systemPops = 0;
    setUp(() {
      PhonePlatformPolicy.debugAndroidPolicy = true;
      systemPops = 0;
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(SystemChannels.platform, (
        call,
      ) async {
        if (call.method == 'SystemNavigator.pop') systemPops++;
        return null;
      });
      addTearDown(() {
        PhonePlatformPolicy.debugAndroidPolicy = false;
        messenger.setMockMethodCallHandler(SystemChannels.platform, null);
      });
    });

    testWidgets("Back from You're in Acme, the first page, leaves the app and "
        'never shows Connect', (tester) async {
      final orgs = await _orgs(tester);
      final connections = Connections(
        MemoryConnectionStorage(),
        null,
        null,
        null,
        null,
        orgs,
      )..askStatus = (_) async => null;
      final roots = Claktories(
        connections: connections,
        localBackend: false,
        open: _open,
        drafts: DeviceDrafts(MemoryDraftStorage()),
      );
      final camera = FakeCamera()..state = CameraAccess.granted;
      tester.view.physicalSize = const Size(393, 852);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(roots.dispose);
      final entry = OverlayEntry(
        builder: (context) {
          final selected = ClaktoriesScope.of(context)!.selected;
          return PhoneClaktories(shell: Shell(key: ObjectKey(selected)));
        },
      );
      await tester.pumpWidget(
        WidgetsApp(
          color: const Color(0xff202020),
          localizationsDelegates: PhonePlatformPolicy.current.localizations,
          builder: (_, _) => ClaktoriesScope(
            claktories: roots,
            child: Builder(
              builder: (context) {
                final selected = ClaktoriesScope.of(context)!.selected;
                return AppScope(
                  backend: selected.backend,
                  login: selected.login,
                  page: selected.page,
                  appBuild: AppBuild(
                    version: 'dev',
                    bundlePath: '',
                    quit: () {},
                  ),
                  drafts: selected.drafts,
                  history: selected.history,
                  connections: connections,
                  camera: camera,
                  child: AppZoom(
                    child: AndroidWindowBackHost(
                      window: selected,
                      child: Overlay(initialEntries: [entry]),
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      );
      await pumpFrames(tester);
      expect(find.byType(PairScreen), findsOneWidget);
      expect(find.text("You're in Acme"), findsOneWidget);
      await sendNativeMethod(
        SystemChannels.navigation,
        const MethodCall('popRoute'),
      );
      await pumpFrames(tester);
      expect(systemPops, 1);
      expect(find.text('Connect to your Claktory'), findsNothing);
      expect(find.text("You're in Acme"), findsOneWidget);
    });
  });
}
