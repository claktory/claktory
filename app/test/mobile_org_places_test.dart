// An organization's Claktories on a phone: in the drawer's rail after the
// person's own, on a ground of their own, and in the Claktories list under
// the organization's name and where it is; one that hasn't let this phone
// in yet is a tile and a row that open its waiting page; and Settings →
// This device lists it with Sign out. With SHOTS set, PNGs of the drawer,
// the list, the waiting page and Settings on an iPhone SE and a Pro Max,
// at the default text size and the largest (AX5):
//   SHOTS=/tmp/org-places flutter test test/mobile_org_places_test.dart
// test-bundle: alone (loads the app's fonts)
import 'dart:async';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/agent_view.dart';
import 'package:factory_app/connections.dart';
import 'package:factory_app/device_account.dart';
import 'package:factory_app/devices.dart' show thisDeviceKind;
import 'package:factory_app/drafts.dart';
import 'package:factory_app/main.dart';
import 'package:factory_app/mobile/device.dart';
import 'package:factory_app/mobile/drawer.dart';
import 'package:factory_app/org/enroll.dart';
import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/org/join_words.dart' show breakingAtDots;
import 'package:factory_app/phone.dart' show PairScreen, phoneOrgEnrollment;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/rail.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/settings_view.dart' show SettingsView;
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart' show OffsetLayer;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'phone_sizes_test.dart' show loadGeist;

final _code = 'factory://?t=${'a' * 64}&name=Origin&e=${'c' * 64}';
const _org = 'QUNNRV9PUkdBTklaQVRJT05fS0VZX19fX19fX19fX18';
const _sales =
    'aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111';
const _ops = 'bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222';
const _acmeAt = 'Acme (acme.claktory.com)';

const _se = Size(375, 667);
const _proMax = Size(440, 956);

/// iOS's largest text size, AX5: its body's 53 points over 17.
const _ax5 = 3.12;

OrgIdentity _acme({OrgState state = OrgState.admitted}) => OrgIdentity(
  answer: LinkAnswer(
    link: Uri.parse('https://acme.claktory.com'),
    name: 'Acme',
    org: _org,
    enroll: 'e' * 64,
  ),
  email: 'ana@acme.com',
  deviceKey: '7' * 64,
  pass: state == OrgState.admitted ? 'the pass' : '',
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
    () => layer.toImage(Offset.zero & boundary.size, pixelRatio: 2),
  );
  final bytes = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.png),
  );
  Directory(folder).createSync(recursive: true);
  File('$folder/$name.png').writeAsBytesSync(bytes!.buffer.asUint8List());
}

/// The organization's link, which never answers: the waiting page asks it
/// how this phone stands, and the test decides instead.
class _Link implements OrgLink {
  final asked = <String>[];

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
  }) {
    asked.add(method);
    return Completer<String>().future;
  }

  @override
  bool passHolds(String pass, String org, String deviceKey) => true;
}

class _App {
  final link = _Link();
  late Connections connections;
  late OrgIdentities orgs;
  final drafts = DeviceDrafts(MemoryDraftStorage());

  Future<void> show(
    WidgetTester tester, {
    Size size = _se,
    double textScale = 1,
    OrgState state = OrgState.admitted,
    bool own = true,
  }) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    debugDeviceCapabilities = const DeviceCapabilities(idiom: Idiom.phone);
    final enrollment = phoneOrgEnrollment;
    phoneOrgEnrollment = (identities) async => Enrollment(
      link: link,
      identities: identities,
      deviceName: 'iPhone',
      platform: 'ios',
    );
    addTearDown(() {
      debugDeviceCapabilities = null;
      debugDefaultTargetPlatformOverride = null;
      phoneOrgEnrollment = enrollment;
    });
    tester.view.physicalSize = size;
    tester.view.devicePixelRatio = 1;
    tester.view.display.size = size;
    tester.view.display.devicePixelRatio = 1;
    tester.platformDispatcher.textScaleFactorTestValue = textScale;
    addTearDown(tester.view.reset);
    addTearDown(tester.view.display.reset);
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    orgs = OrgIdentities(
      MemoryOrgIdentityStore(),
      reach: (identity) async => const OrgPlaces(
        serial: 1,
        person: 'ana@acme.com',
        places: [
          OrgPlace(endpoint: _sales, name: 'Sales'),
          OrgPlace(endpoint: _ops, name: 'Ops'),
        ],
      ),
    );
    await tester.runAsync(() => orgs.keep(_acme(state: state)));
    connections = Connections(
      MemoryConnectionStorage(),
      null,
      null,
      null,
      DeviceAccount(),
      orgs,
    );
    if (own) connections.use(parsePairingCode(_code));
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpWidget(
      FactoryApp(
        drafts: drafts,
        connections: connections,
        localBackend: false,
        open: (target) {
          final backend = RecordingBackend(localBackend: false)
            ..connectTo(target);
          backend.workspace.apply(
            Workspace(
              agents: [Agent(id: 'rivet', name: 'Rivet', modelAvailable: true)],
              selectedAgentId: 'rivet',
              settings: Settings(userName: 'Ana', name: target?.name ?? ''),
            ),
          );
          return backend;
        },
      ),
    );
    await pumpFrames(tester);
  }

  Claktories claktories(WidgetTester tester) =>
      ClaktoriesScope.of(tester.element(find.byType(PhoneClaktories)))!;

  String shown(WidgetTester tester) =>
      claktories(tester).selected.target?.name ?? '';

  Future<void> openDrawer(WidgetTester tester) async {
    await tester.tap(
      find.descendant(
        of: find.byType(AgentView),
        matching: find.bySemanticsLabel('Menu'),
      ),
    );
    await pumpFrames(tester);
    expect(
      tester
          .state<PhoneDrawerHostState>(find.byType(PhoneDrawerHost))
          .drawerOpen,
      isTrue,
    );
  }

  /// The Claktories list: from the drawer's "Claktories" row at the
  /// largest sizes, where the rail gives way to it.
  Future<void> openList(WidgetTester tester) async {
    await openDrawer(tester);
    await tester.tap(find.bySemanticsLabel(RegExp('^Claktories')).first);
    await pumpFrames(tester);
    expect(find.byType(ClaktoryList), findsOneWidget);
  }
}

void main() {
  setUpAll(loadGeist);

  for (final (phone, size) in [('se', _se), ('promax', _proMax)]) {
    testWidgets("$phone: the drawer's rail shows the organization's "
        "Claktories after the person's own, each named with its "
        'organization, and a tap shows one', (tester) async {
      final app = _App();
      await app.show(tester, size: size);
      await app.openDrawer(tester);
      final rail = find.byType(PhoneClaktoryRail);
      Finder tile(String label) =>
          find.descendant(of: rail, matching: _labeled(label));
      final origin = tester.getCenter(tile('Origin'));
      final sales = tester.getCenter(tile('Sales · $_acmeAt'));
      final ops = tester.getCenter(tile('Ops · $_acmeAt'));
      expect(origin.dy < sales.dy && sales.dy < ops.dy, isTrue);
      // Under the person's own, past the hairline between them.
      expect(sales.dy - origin.dy, greaterThan(46));
      expect(tester.getSize(tile('Ops · $_acmeAt')).height, 46);
      expect(tester.takeException(), isNull);
      await _shot(tester, '$phone-1.0-drawer');

      await tester.tap(tile('Ops · $_acmeAt'));
      await pumpFrames(tester);
      expect(app.shown(tester), 'Ops');
    });

    testWidgets('$phone at AX5: the Claktories list puts the '
        "organization's under its name and where it is", (tester) async {
      final app = _App();
      await app.show(tester, size: size, textScale: _ax5);
      await app.openList(tester);
      final heading = _labeled(_acmeAt);
      expect(heading, findsOneWidget);
      final list = find.byType(ClaktoryList);
      final origin = tester.getTopLeft(
        find.descendant(of: list, matching: find.text('Origin')),
      );
      final sales = tester.getTopLeft(
        find.descendant(of: list, matching: find.text('Sales')),
      );
      expect(origin.dy < tester.getTopLeft(heading).dy, isTrue);
      expect(tester.getTopLeft(heading).dy < sales.dy, isTrue);
      expect(_labeled('Sales · $_acmeAt'), findsOneWidget);
      expect(tester.takeException(), isNull);
      await _shot(tester, '$phone-ax5-list');

      await tester.tap(find.descendant(of: list, matching: find.text('Ops')));
      await pumpFrames(tester);
      expect(find.byType(ClaktoryList), findsNothing);
      expect(app.shown(tester), 'Ops');
    });

    for (final scale in [1.0, _ax5]) {
      testWidgets('$phone at ${scale}x: Settings → This device lists the '
          'organization, its Sign out under what it says', (tester) async {
        final app = _App();
        await app.show(tester, size: size, textScale: scale);
        app.claktories(tester).selected.page.value = AppPage.settings;
        await pumpFrames(tester);
        final words = find.text(
          breakingAtDots(
            'acme.claktory.com · ana@acme.com · Signed in with Google',
          ),
        );
        final section = find.text('This $thisDeviceKind');
        await tester.scrollUntilVisible(
          section,
          200,
          scrollable: find
              .descendant(
                of: find.byType(SettingsView),
                matching: find.byType(Scrollable),
              )
              .first,
        );
        await pumpFrames(tester);
        await tester.tap(section);
        await pumpFrames(tester);
        await revealInSettings(tester, words, section: 'device');
        final signOut = find.text('Sign out of Acme…');
        await tester.ensureVisible(signOut);
        await pumpFrames(tester);
        expect(
          tester.getTopLeft(signOut).dy,
          greaterThan(tester.getBottomLeft(words).dy),
        );
        expect(tester.takeException(), isNull);
        await _shot(tester, '$phone-$scale-settings');

        await tester.tap(signOut);
        await pumpFrames(tester);
        expect(
          find.text('Sign out of Acme on this $thisDeviceKind?'),
          findsOneWidget,
        );
      });
    }
  }

  group('waiting to be let in', () {
    // Read once the test has made this an iPhone.
    String label() =>
        '$_acmeAt · Waiting for Acme to allow this $thisDeviceKind';

    testWidgets("the drawer's rail has a tile for it, which shows its "
        'waiting page; Back returns to the conversation', (tester) async {
      final app = _App();
      await app.show(tester, state: OrgState.waiting);
      await app.openDrawer(tester);
      expect(_labeled('Sales · $_acmeAt'), findsNothing);
      await _shot(tester, 'se-1.0-drawer-waiting');
      await tester.tap(_labeled(label()));
      await pumpFrames(tester);
      expect(
        find.text('Waiting for Acme to allow this $thisDeviceKind'),
        findsOneWidget,
      );
      expect(
        find.text(breakingAtDots('Signed in as ana@acme.com')),
        findsOneWidget,
      );
      expect(tester.takeException(), isNull);
      await _shot(tester, 'se-1.0-waiting');

      await tester.tap(find.text('Origin'));
      await pumpFrames(tester);
      expect(find.byType(AgentView), findsOneWidget);
      expect(app.shown(tester), 'Origin');
    });

    testWidgets('the list has a row for it; removed from this phone on '
        'its page, the list shows again without it', (tester) async {
      final app = _App();
      await app.show(tester, state: OrgState.waiting, textScale: _ax5);
      await app.openList(tester);
      expect(_labeled(_acmeAt), findsOneWidget);
      await tester.tap(_labeled(label()));
      await pumpFrames(tester);
      expect(
        find.text('Waiting for Acme to allow this $thisDeviceKind'),
        findsOneWidget,
      );
      await tester.runAsync(() => app.orgs.forget(_org));
      await pumpFrames(tester);
      expect(find.byType(ClaktoryList), findsOneWidget);
      expect(_labeled(label()), findsNothing);
      expect(_labeled(_acmeAt), findsNothing);
    });

    testWidgets('a phone with nothing else opens on its waiting page, and '
        'its first Claktory shows once it is let in', (tester) async {
      final app = _App();
      await app.show(tester, state: OrgState.waiting, own: false);
      expect(find.byType(PairScreen), findsOneWidget);
      expect(
        find.text('Waiting for Acme to allow this $thisDeviceKind'),
        findsOneWidget,
      );

      final admitted = _acme();
      await tester.runAsync(() => app.orgs.keep(admitted));
      app.orgs.open(admitted);
      await pumpFrames(tester);
      expect(find.byType(PairScreen), findsNothing);
      expect(app.shown(tester), 'Sales');
    });
  });
}
