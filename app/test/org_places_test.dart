// An organization's Claktories on this device: reached as that
// organization's identity (its own key, relays and pass, never the
// person's), grouped in the rail after the person's own, the pages one
// shows when it turns this device away, and signing out of the
// organization here.
import 'dart:async';

import 'package:factory_app/backend.dart' show RequestFailure;
import 'package:factory_app/connection.dart';
import 'package:factory_app/connections.dart';
import 'package:factory_app/device_account.dart';
import 'package:factory_app/devices.dart' show thisDeviceKind;
import 'package:factory_app/drafts.dart';
import 'package:factory_app/main.dart';
import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/org/join_words.dart' show breakingAtDots;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/rail.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:factory_app/tunnel_client.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/gestures.dart' show kSecondaryButton;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'device_confirm_test.dart'
    show FakeAccountApi, answering, signIn, signedIn;
import 'harness.dart';
import 'reconnect_from_scratch_test.dart' show until;
import 'tunnel_test.dart' show FakeTunnel, backendWith, helloServer;

const _org = 'QUNNRV9PUkdBTklaQVRJT05fS0VZX19fX19fX19fX18';
const _sales =
    'aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111';
const _ops = 'bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222';
final _acmeKey = '7' * 64;
const _relay = 'https://relay.acme.example/';
const _acmeAt = 'Acme (acme.claktory.com)';

const _both = [
  OrgPlace(endpoint: _sales, name: 'Sales'),
  OrgPlace(endpoint: _ops, name: 'Ops'),
];

/// Where Acme lets this device go, as it signs it now.
var _signed = _both;
var _serial = 0;

Future<OrgPlaces> _reach(OrgIdentity identity) async =>
    OrgPlaces(serial: ++_serial, person: 'ana@acme.com', places: _signed);

/// Acme's identities, asking it where they may go.
OrgIdentities _identities([OrgIdentityStore? store]) =>
    OrgIdentities(store ?? MemoryOrgIdentityStore(), reach: _reach);

/// Acme now signs [places] for this device, and it's asked again.
Future<void> _signs(OrgIdentities orgs, List<OrgPlace> places) async {
  _signed = places;
  await orgs.askPlaces(orgs.all.single);
}

OrgIdentity _acme({OrgState state = OrgState.admitted}) => OrgIdentity(
  answer: LinkAnswer(
    link: Uri.parse('https://acme.claktory.com'),
    name: 'Acme',
    org: _org,
    enroll: 'e' * 64,
    relays: const [_relay],
    lookup: 'https://acme.example/pkarr',
  ),
  email: 'ana@acme.com',
  deviceKey: _acmeKey,
  pass: state == OrgState.admitted ? 'the pass' : '',
);

Future<OrgIdentities> _orgs([OrgIdentity? identity]) async {
  final orgs = _identities();
  await orgs.keep(identity ?? _acme());
  return orgs;
}

Finder _labeled(String label) => find.byWidgetPredicate(
  (w) => w is Semantics && w.properties.label == label,
);

/// Tunnels that also reach an organization's Claktories, recording which
/// way each was opened.
class _Tunnels implements OrgTunnels {
  _Tunnels(this.tunnel);

  final FakeTunnel tunnel;
  final personal = <String>[];
  final org = <(String, String, List<String>)>[];
  final lookups = <String>[];
  final orgKeys = <String>[];

  @override
  Future<Tunnel> open({
    required String deviceKey,
    required String endpointId,
    required List<String> relays,
    List<String> addresses = const [],
    String lookup = '',
  }) async {
    personal.add(endpointId);
    return tunnel;
  }

  @override
  Future<Tunnel> openOrg({
    required String deviceKey,
    required String org,
    required String endpointId,
    required List<String> relays,
    List<String> addresses = const [],
    String lookup = '',
  }) async {
    this.org.add((deviceKey, endpointId, relays));
    orgKeys.add(org);
    lookups.add(lookup);
    return tunnel;
  }

  @override
  Future<({String device, String backend})> pairingIds({
    required String deviceKey,
    required String endpointId,
  }) async => (device: 'b' * 64, backend: 'a' * 64);
}

void main() {
  setUp(() => _signed = _both);

  TestWidgetsFlutterBinding.ensureInitialized();

  group('Connections', () {
    test("an organization's Claktories are reached on its identity's key "
        'and pass, never one made here, and no pasted code is one', () async {
      final storage = MemoryConnectionStorage();
      final connections = Connections(
        storage,
        null,
        null,
        null,
        null,
        await _orgs(),
      );
      final places = connections.orgPlaces;
      expect(places.map((place) => place.name), ['Sales', 'Ops']);
      final sales = places.first;
      expect(sales.ofOrg, isTrue);
      expect(sales.orgName, 'Acme');
      expect(sales.relays, [_relay]);
      expect(connections.deviceKey(sales, make: () => 'made'), _acmeKey);
      expect(connections.orgPass(sales), 'the pass');
      expect(connections.saved, isEmpty, reason: "it's no pairing");
      expect(parsePairingCode(sales.code), isNull);
      expect(parsePairingCode(sales.code, fromAccount: true), isNull);

      final waiting = Connections(
        MemoryConnectionStorage(),
        null,
        null,
        null,
        null,
        await _orgs(_acme(state: OrgState.waiting)),
      );
      expect(waiting.orgPlaces, isEmpty, reason: 'nothing until let in');
    });

    test('the one shown stays shown after a relaunch; signing out of the '
        'organization takes its Claktories and identity off', () async {
      final storage = MemoryConnectionStorage();
      final store = MemoryOrgIdentityStore();
      final orgs = _identities(store);
      await orgs.keep(_acme());
      final connections = Connections(storage, null, null, null, null, orgs);
      connections.use(connections.orgPlaces.last);
      await pumpEventQueue();

      final again = await Connections.load(storage, orgs: _identities(store));
      // Shown again once Acme says this device may still go there.
      expect(again.current, isNull);
      await again.orgs.refresh();
      expect(again.current?.name, 'Ops');
      expect(again.current?.ofOrg, isTrue);
      expect(again.saved, isEmpty);

      await again.signOutOf(_org);
      expect(again.orgPlaces, isEmpty);
      expect(again.current, isNull);
      expect(again.orgs.all, isEmpty);
      expect(store.kept, isEmpty);
    });

    test('a place its organization no longer lists stops showing', () async {
      final orgs = await _orgs();
      final connections = Connections(
        MemoryConnectionStorage(),
        null,
        null,
        null,
        null,
        orgs,
      );
      connections.use(connections.orgPlaces.last);
      expect(connections.current?.name, 'Ops');
      await _signs(orgs, const [OrgPlace(endpoint: _sales, name: 'Sales')]);
      expect(connections.current, isNull);
    });
  });

  test("an organization's Claktory gets its pass in the Hello, no token, "
      "and a tunnel of the identity's own on its relays alone", () async {
    final (server, hello) = await helloServer();
    final tunnels = _Tunnels(FakeTunnel(server.port));
    final connections = Connections(
      MemoryConnectionStorage(),
      null,
      null,
      null,
      null,
      await _orgs(),
    );
    final backend = backendWith(tunnels)
      ..deviceKey = connections.deviceKey
      ..orgPass = connections.orgPass;
    backend.connectTo(connections.orgPlaces.first);
    unawaited(backend.run());

    final message = await hello.timeout(const Duration(seconds: 5));
    expect(message.hello.orgPass, 'the pass');
    expect(message.hello.token, isEmpty);
    expect(tunnels.personal, isEmpty, reason: 'never the personal endpoint');
    final (key, endpoint, relays) = tunnels.org.single;
    expect((key, endpoint), (_acmeKey, _sales));
    expect(relays, [_relay]);
    expect(tunnels.lookups.single, 'https://acme.example/pkarr');
    expect(
      tunnels.orgKeys.single,
      _org,
      reason: "each relay connection says it's the organization's",
    );
    await backend.close();
    await server.close(force: true);
  });

  test("a device signed in to its account shows an organization's Claktory "
      'no assertion, never asks claktory.com about its key, and never offers '
      'to confirm', () async {
    final (server, hello) = await answering(null);
    final connections = Connections(
      MemoryConnectionStorage(),
      null,
      null,
      null,
      null,
      await _orgs(),
    );
    final api = FakeAccountApi();
    final backend = backendWith(_Tunnels(FakeTunnel(server.port)))
      ..deviceKey = connections.deviceKey
      ..orgPass = connections.orgPass
      ..account = signedIn(api);
    backend.connectTo(connections.orgPlaces.first);
    unawaited(backend.run());

    final sent = (await hello.timeout(const Duration(seconds: 5))).hello;
    expect(sent.orgPass, 'the pass');
    expect(sent.assertion, isEmpty);
    expect(sent.canConfirm, isFalse);
    expect(api.asked, isEmpty);
    await backend.close();
    await server.close(force: true);
  });

  test("signing in while on an organization's Claktory asks claktory.com "
      'nothing and never connects again', () async {
    final hellos = <Hello>[];
    final (server, _) = await answering((message) {
      if (!message.hasHello()) return null;
      hellos.add(message.hello);
      return ServerMessage(
        welcome: Welcome(
          deviceId: 'd9',
          cannotApprove: "This device can't approve here.",
          confirmByMs: Int64(
            DateTime.now().add(const Duration(days: 7)).millisecondsSinceEpoch,
          ),
        ),
      );
    });
    final connections = Connections(
      MemoryConnectionStorage(),
      null,
      null,
      null,
      null,
      await _orgs(),
    );
    final api = FakeAccountApi();
    final account = DeviceAccount(key: 'k' * 64, open: (_, _) => api);
    final backend = backendWith(_Tunnels(FakeTunnel(server.port)))
      ..deviceKey = connections.deviceKey
      ..orgPass = connections.orgPass
      ..account = account;
    backend.connectTo(connections.orgPlaces.first);
    unawaited(backend.run());
    await until(() => backend.connected.value);

    await signIn(account);
    await Future<void>.delayed(const Duration(milliseconds: 300));
    expect(account.signedIn, isTrue);
    expect(hellos, hasLength(1));
    expect(api.asked, isEmpty);
    await backend.close();
    await server.close(force: true);
  });

  test("a request an organization's Claktory refuses (the owner's name, "
      'say) is only that request\'s error: the device stays connected, '
      'never turned away, and keeps its key and pass', () async {
    final (server, _) = await answering((message) {
      if (message.hasHello()) {
        return ServerMessage(welcome: Welcome(deviceId: 'd9'));
      }
      if (message.hasUpdateSettings()) {
        return ServerMessage(
          error: Error(
            code: ErrorCode.ERROR_CODE_NO_GRANT,
            message: "You don't have access to do this on this Claktory.",
          ),
        );
      }
      return null;
    });
    final connections = Connections(
      MemoryConnectionStorage(),
      null,
      null,
      null,
      null,
      await _orgs(),
    );
    final backend = backendWith(_Tunnels(FakeTunnel(server.port)))
      ..deviceKey = connections.deviceKey
      ..orgPass = connections.orgPass;
    backend.connectTo(connections.orgPlaces.first);
    unawaited(backend.run());
    await until(() => backend.connected.value);

    await expectLater(
      backend.updateSettings(UpdateSettings(userName: 'Matt')),
      throwsA(isA<RequestFailure>()),
    );
    await Future<void>.delayed(const Duration(milliseconds: 100));
    expect(backend.refused.value, isNull);
    expect(backend.connected.value, isTrue);
    final kept = connections.orgs.of(_org)!;
    expect((kept.deviceKey, kept.pass), (_acmeKey, 'the pass'));
    expect(connections.orgPlaces, hasLength(2));
    await backend.close();
    await server.close(force: true);
  });

  group('in the app', () {
    late Connections connections;
    late Map<String, RecordingBackend> backends;
    late List<OrgIdentity> asked;

    Future<void> show(
      WidgetTester tester, {
      OrgIdentities? orgs,
      String userName = 'Matt',
    }) async {
      tester.view.physicalSize = const Size(1200, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      backends = {};
      asked = [];
      connections = Connections(
        MemoryConnectionStorage(),
        null,
        null,
        null,
        null,
        orgs ?? await tester.runAsync(_orgs),
      )..askStatus = (identity) async => asked.add(identity);
      await tester.pumpWidget(
        FactoryApp(
          drafts: DeviceDrafts(MemoryDraftStorage()),
          connections: connections,
          open: (target) {
            final backend = RecordingBackend()..connectTo(target);
            backend.workspace.apply(
              Workspace(
                settings: Settings(
                  userName: target?.ofOrg ?? false ? userName : 'Matt',
                  name: target?.name ?? '',
                ),
              ),
            );
            return backends[target?.code ?? ''] = backend;
          },
          localBackend: true,
        ),
      );
      await pumpFrames(tester);
    }

    RecordingBackend backendOf(String name) => backends.entries
        .firstWhere((entry) => entry.value.target?.name == name)
        .value;

    testWidgets("the rail shows the organization's Claktories after the "
        "person's own, each named with its organization", (tester) async {
      await show(tester);
      final rail = find.byType(ClaktoryRail);
      expect(_labeled('This Mac'), findsOneWidget);
      expect(_labeled('Sales · $_acmeAt'), findsOneWidget);
      expect(_labeled('Ops · $_acmeAt'), findsOneWidget);
      final mac = tester.getTopLeft(_labeled('This Mac')).dy;
      final sales = tester.getTopLeft(_labeled('Sales · $_acmeAt')).dy;
      final ops = tester.getTopLeft(_labeled('Ops · $_acmeAt')).dy;
      expect(mac < sales && sales < ops, isTrue);
      expect(rail, findsOneWidget);

      await tester.tap(_labeled('Sales · $_acmeAt'));
      await pumpFrames(tester);
      expect(connections.current?.name, 'Sales');
      final backend = backendOf('Sales');
      expect(Connection(backend).line, '$_acmeAt · Connected to Sales');
    });

    testWidgets("an organization's Claktory's own form: named with its "
        'organization, no Name or Color, and Sign out of it in place of '
        'Remove', (tester) async {
      await show(tester);
      await tester.tap(_labeled('Sales · $_acmeAt'), buttons: kSecondaryButton);
      await pumpFrames(tester);
      expect(find.text('Sales · Acme'), findsOneWidget);
      expect(find.text('acme.claktory.com · Organization'), findsOneWidget);
      expect(find.text('Name'), findsNothing);
      expect(find.text('Color'), findsNothing);
      expect(find.text('Remove…'), findsNothing);

      await tester.tap(find.text('Sign out of Acme…'));
      await pumpFrames(tester);
      expect(
        find.text('Sign out of Acme on this $thisDeviceKind?'),
        findsOneWidget,
      );
      await tester.tap(find.text('Cancel'));
      await pumpFrames(tester);
      expect(find.text('Sales · Acme'), findsOneWidget, reason: 'back');

      await tester.tap(find.text('Sign out of Acme…'));
      await pumpFrames(tester);
      await tester.tap(find.text('Sign out'));
      await tester.runAsync(pumpEventQueue);
      await pumpFrames(tester);
      expect(connections.orgs.all, isEmpty);
      expect(_labeled('Sales · $_acmeAt'), findsNothing);
      expect(find.text('Sales · Acme'), findsNothing, reason: 'closed');
    });

    testWidgets('an organization just joined shows its first Claktory', (
      tester,
    ) async {
      await show(tester);
      expect(connections.current, isNull);
      connections.orgs.open(connections.orgs.all.single);
      await pumpFrames(tester);
      expect(connections.current?.name, 'Sales');
    });

    testWidgets("an organization's Claktory never asks the person's name: "
        "it's its owner's, which a grant shows blank and never lets the "
        'device set', (tester) async {
      await show(tester, userName: '');
      await tester.tap(_labeled('Sales · $_acmeAt'));
      await pumpFrames(tester);
      expect(connections.current?.name, 'Sales');
      expect(find.text("What's your name?"), findsNothing);
      expect(
        backendOf('Sales').sent.where((m) => m.hasUpdateSettings()),
        isEmpty,
      );
    });

    testWidgets('one that keeps this device waiting has a tile saying so', (
      tester,
    ) async {
      await show(
        tester,
        orgs: await tester.runAsync(
          () => _orgs(_acme(state: OrgState.waiting)),
        ),
      );
      expect(
        _labeled('$_acmeAt · Waiting for Acme to allow this $thisDeviceKind'),
        findsOneWidget,
      );
      expect(_labeled('Sales · $_acmeAt'), findsNothing);
    });

    testWidgets('one that gives the person nothing any more says so while '
        "the organization is asked again, and goes once it's off the list", (
      tester,
    ) async {
      await show(tester);
      await tester.tap(_labeled('Sales · $_acmeAt'));
      await pumpFrames(tester);
      final backend = backendOf('Sales');
      backend.refusedFor = ErrorCode.ERROR_CODE_NO_GRANT;
      backend.connected.value = false;
      backend.refused.value = "You don't have access to this Claktory.";
      await pumpFrames(tester);
      expect(find.text("You don't have access to Sales"), findsOneWidget);
      expect(
        find.text('An admin at Acme can give you access.'),
        findsOneWidget,
      );
      expect(find.text('acme.claktory.com'), findsOneWidget);
      expect(asked.single.org, _org);

      await tester.runAsync(
        () => _signs(connections.orgs, const [
          OrgPlace(endpoint: _ops, name: 'Ops'),
        ]),
      );
      await pumpFrames(tester);
      expect(_labeled('Sales · $_acmeAt'), findsNothing);
      expect(_labeled('Ops · $_acmeAt'), findsOneWidget);
    });

    testWidgets('one that no longer takes its pass asks to sign in again, '
        'and removing it signs out of the organization here', (tester) async {
      await show(tester);
      await tester.tap(_labeled('Ops · $_acmeAt'));
      await pumpFrames(tester);
      final backend = backendOf('Ops');
      backend.refusedFor = ErrorCode.ERROR_CODE_UNAUTHORIZED;
      backend.connected.value = false;
      backend.refused.value = 'Sign in to your organization again.';
      await pumpFrames(tester);
      expect(find.text('Sign in to Acme again'), findsOneWidget);
      expect(find.text('Sign in again'), findsOneWidget);
      expect(find.text('acme.claktory.com'), findsOneWidget);
      expect(asked, isEmpty, reason: 'asked again only for a missing grant');

      await tester.tap(find.text('Remove from this $thisDeviceKind…'));
      await pumpFrames(tester);
      expect(
        find.text('Remove Acme from this $thisDeviceKind?'),
        findsOneWidget,
      );
      await tester.tap(find.text('Remove'));
      await tester.runAsync(pumpEventQueue);
      await pumpFrames(tester);
      expect(connections.orgs.all, isEmpty);
      expect(_labeled('Ops · $_acmeAt'), findsNothing);
      expect(connections.current, isNull);
    });
  });

  testWidgets('Settings → This Mac lists the organization, with Sign out', (
    tester,
  ) async {
    final harness = Harness(Workspace(settings: Settings(userName: 'Matt')));
    await tester.runAsync(() => harness.connections.orgs.keep(_acme()));
    await harness.show(tester);
    harness.page.value = AppPage.settings;
    await pumpFrames(tester);
    final row = find.text(
      breakingAtDots(
        'acme.claktory.com · ana@acme.com · Signed in with Google',
      ),
    );
    await revealInSettings(tester, row, section: 'device');
    expect(row, findsOneWidget);
    await tester.tap(find.text('Sign out of Acme…'));
    await pumpFrames(tester);
    expect(
      find.text('Sign out of Acme on this $thisDeviceKind?'),
      findsOneWidget,
    );
    await tester.tap(find.text('Sign out'));
    await tester.runAsync(pumpEventQueue);
    await pumpFrames(tester);
    expect(harness.connections.orgs.all, isEmpty);
    expect(row, findsNothing);
  });

  testWidgets("an organization whose link now answers for another says so in "
      'Settings → This Mac, by the address it was joined at, with only Sign '
      'out', (tester) async {
    final harness = Harness(Workspace(settings: Settings(userName: 'Matt')));
    final orgs = harness.connections.orgs;
    await tester.runAsync(() => orgs.keep(_acme()));
    orgs.resolve = (link) async =>
        LinkAnswer(link: link, name: 'Evil', org: 'b3RoZXI', enroll: 'e' * 64);
    await tester.runAsync(orgs.refresh);
    await harness.show(tester);
    harness.page.value = AppPage.settings;
    await pumpFrames(tester);
    final row = find.text('Now a different organization');
    await revealInSettings(tester, row, section: 'device');
    expect(row, findsOneWidget);
    expect(
      find.text(
        'acme.claktory.com now belongs to a different organization than the '
        'one this $thisDeviceKind joined, so this $thisDeviceKind '
        "doesn't connect to it. To join again, sign out first.",
      ),
      findsOneWidget,
    );
    expect(find.textContaining('Evil'), findsNothing);
    expect(harness.connections.orgPlaces, isEmpty);
    await tester.ensureVisible(find.text('Sign out of acme.claktory.com…'));
    await pumpFrames(tester);
    await tester.tap(find.text('Sign out of acme.claktory.com…'));
    await pumpFrames(tester);
    expect(
      find.text('Sign out of acme.claktory.com on this $thisDeviceKind?'),
      findsOneWidget,
    );
    expect(
      find.text(
        'This $thisDeviceKind forgets acme.claktory.com, and nothing changes '
        'there. To join an organization again, use Join an organization '
        'with its address.',
      ),
      findsOneWidget,
    );
  });
}
