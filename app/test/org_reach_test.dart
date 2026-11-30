// Where an organization lets this device go: asked of its door
// (`v1/reach`, signed by the device's endpoint key), else of its Claktory
// (`org.status`), and taken only as places sealed to this device that
// open; nothing else in either answer is ever a place.
import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:factory_app/org/enroll.dart';
import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/org_reach.dart';
import 'package:factory_app/tunnel/api/link.dart' show OrgReachRequest;
import 'package:flutter_test/flutter_test.dart';

const _org = 'b3JnLWFjbWU';
const _sales =
    'aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111';
const _hq = 'bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222';

class _Link implements OrgLink {
  final asked = <String>[];
  String said = '{}';
  LinkFailure? fails;

  @override
  Future<String> request({
    required LinkAnswer answer,
    required String deviceKey,
    required String method,
    required String body,
    String? ticket,
    String? pass,
  }) async {
    asked.add(method);
    if (fails case final failure?) throw failure;
    return said;
  }

  @override
  String newDeviceKey() => 'key1';

  @override
  String endpointHex(String deviceKey) => 'endpoint-of-$deviceKey';

  @override
  bool passHolds(String pass, String org, String deviceKey) => true;
}

/// An organization's door on this computer, answering `POST /door/v1/reach`
/// as [answer] says.
class _Door {
  _Door._(this._server) {
    _server.listen((request) async {
      final body = await utf8.decodeStream(request);
      asked.add((
        method: request.method,
        path: request.uri.path,
        headers: {
          for (final name in [
            'claktory-endpoint',
            'claktory-time',
            'claktory-signature',
          ])
            name: request.headers.value(name),
        },
        body: body,
      ));
      final (status, text) = answer();
      request.response.statusCode = status;
      if (status == HttpStatus.found) {
        request.response.headers.set('location', '/elsewhere');
      }
      request.response.write(text);
      await request.response.close();
    });
  }

  static Future<_Door> start() async =>
      _Door._(await HttpServer.bind(InternetAddress.loopbackIPv4, 0));

  final HttpServer _server;
  final asked =
      <
        ({
          String method,
          String path,
          Map<String, String?> headers,
          String body,
        })
      >[];
  (int, String) Function() answer = () => (HttpStatus.ok, '{}');

  String get url => 'http://127.0.0.1:${_server.port}/door/';

  Future<void> close() => _server.close(force: true);
}

/// Places as the organization seals them for [deviceKey], in this test's
/// stand-in for the seal: what [_open] opens for that key alone.
String _sealed(String deviceKey, int serial, List<OrgPlace> places) =>
    'sealed-for-$deviceKey:$serial:${jsonEncode([
      for (final place in places) [place.endpoint, place.name, place.role.name],
    ])}';

/// The device's open, as far as this test goes: only places sealed to its
/// own key.
OrgPlaces? _open(String sealed, OrgIdentity identity) {
  final prefix = 'sealed-for-${identity.deviceKey}:';
  if (!sealed.startsWith(prefix)) return null;
  final [serial, list] = sealed.substring(prefix.length).split(':');
  return OrgPlaces(
    serial: int.parse(serial),
    iat: int.parse(serial),
    person: 'ana@acme.com',
    places: [
      for (final [endpoint as String, name as String, role as String]
          in jsonDecode(list) as List)
        OrgPlace(
          endpoint: endpoint,
          name: name,
          role: OrgRole.values.byName(role),
        ),
    ],
  );
}

OrgIdentity _acme({String door = '', String pass = 'pass-for-key1'}) =>
    OrgIdentity(
      answer: LinkAnswer(
        link: Uri.parse('https://acme.claktory.com'),
        name: 'Acme',
        org: _org,
        enroll: 'ab' * 32,
        door: door,
      ),
      deviceKey: 'key1',
      pass: pass,
    );

void main() {
  late _Door door;
  late _Link link;
  late List<({String deviceKey, String door})> signed;
  late List<String> said;

  OrgReachRequest sign(String deviceKey, String to) {
    signed.add((deviceKey: deviceKey, door: to));
    return OrgReachRequest(
      url: '${to}v1/reach',
      headers: const [
        ('Claktory-Endpoint', 'endpoint-of-key1'),
        ('Claktory-Time', '1700000000'),
        ('Claktory-Signature', 'signature-of-key1'),
      ],
      body: '{}',
    );
  }

  Future<OrgPlaces> reach(OrgIdentity identity) => reachPlaces(
    identity,
    link: link,
    open: _open,
    sign: sign,
    say: said.add,
    load: () async {},
  );

  final fromDoor = _sealed('key1', 2, const [
    OrgPlace(endpoint: _sales, name: 'Sales'),
    OrgPlace(endpoint: _hq, name: 'Acme HQ', role: OrgRole.org),
  ]);
  final fromStatus = _sealed('key1', 1, const [
    OrgPlace(endpoint: _sales, name: 'Sales'),
  ]);

  setUp(() async {
    door = await _Door.start();
    link = _Link()
      ..said = jsonEncode({'state': 'admitted', 'sealed_places': fromStatus});
    signed = [];
    said = [];
  });
  tearDown(() => door.close());

  test("the door's places, signed for by this device's key, are where it may "
      "go, and its Claktory isn't asked", () async {
    door.answer = () => (HttpStatus.ok, jsonEncode({'places': fromDoor}));
    final places = await reach(_acme(door: door.url));

    expect(places.serial, 2);
    expect(places.places, const [
      OrgPlace(endpoint: _sales, name: 'Sales'),
      OrgPlace(endpoint: _hq, name: 'Acme HQ', role: OrgRole.org),
    ]);
    expect(signed, [(deviceKey: 'key1', door: door.url)]);
    final asked = door.asked.single;
    expect(asked.method, 'POST');
    expect(asked.path, '/door/v1/reach');
    expect(asked.body, '{}');
    expect(asked.headers, {
      'claktory-endpoint': 'endpoint-of-key1',
      'claktory-time': '1700000000',
      'claktory-signature': 'signature-of-key1',
    });
    expect(link.asked, isEmpty);
    expect(said, ['org-reach: door']);
  });

  test("nothing is signed or opened before the app's Rust has loaded, "
      'which the first ask after a start may come before', () async {
    door.answer = () => (HttpStatus.ok, jsonEncode({'places': fromDoor}));
    final loaded = Completer<void>();
    final opened = <String>[];
    final asking = reachPlaces(
      _acme(door: door.url),
      link: link,
      open: (sealed, identity) {
        opened.add(sealed);
        return _open(sealed, identity);
      },
      sign: sign,
      say: said.add,
      load: () => loaded.future,
    );
    await Future<void>.delayed(const Duration(milliseconds: 50));
    expect(signed, isEmpty);
    expect(opened, isEmpty);
    expect(door.asked, isEmpty);
    loaded.complete();
    expect((await asking).serial, 2);
    expect(signed, hasLength(1));
    expect(opened, [fromDoor]);
    expect(said, ['org-reach: door']);
  });

  test("with no door, or one that doesn't know this device, can't be "
      "reached or answers anything else, its Claktory's sealed places are "
      'where it may go', () async {
    Future<void> fallsBack(String reason, String outcome) async {
      link.asked.clear();
      said.clear();
      final places = await reach(_acme(door: door.url));
      expect(said, ['org-reach: $outcome status=opened'], reason: reason);
      expect(places.serial, 1, reason: reason);
      expect(places.places, const [
        OrgPlace(endpoint: _sales, name: 'Sales'),
      ], reason: reason);
      expect(link.asked, ['org.status'], reason: reason);
    }

    link.asked.clear();
    expect((await reach(_acme())).serial, 1, reason: 'no door');
    expect(link.asked, ['org.status']);
    expect(signed, isEmpty, reason: 'no door is asked');
    expect(said, ['org-reach: fallback-no-door status=opened']);

    door.answer = () => (HttpStatus.notFound, '{"code":"unknown"}');
    await fallsBack('unknown to the door', 'fallback-404');
    door.answer = () => (HttpStatus.internalServerError, '');
    await fallsBack('a server error', 'fallback-refused');
    door.answer = () => (HttpStatus.found, '');
    await fallsBack('a redirect, not followed', 'fallback-refused');
    door.answer = () => (HttpStatus.ok, 'not json');
    await fallsBack('not JSON', 'fallback-refused');
    door.answer = () => (HttpStatus.ok, '{"places": 3}');
    await fallsBack('no places', 'fallback-refused');
    door.answer = () =>
        (HttpStatus.ok, jsonEncode({'places': 'x' * mostReachAnswer}));
    await fallsBack('longer than a reach answer may be', 'fallback-refused');
    door.answer = () =>
        (HttpStatus.ok, jsonEncode({'places': _sealed('key2', 2, const [])}));
    await fallsBack('places sealed to another device', 'fallback-unopened');
    expect(
      door.asked.where((asked) => asked.path != '/door/v1/reach'),
      isEmpty,
    );

    final url = door.url;
    await door.close();
    link.asked.clear();
    said.clear();
    final places = await reach(_acme(door: url));
    expect(places.serial, 1, reason: 'the door unreachable');
    expect(link.asked, ['org.status']);
    expect(said, ['org-reach: fallback-unreachable status=opened']);

    said.clear();
    expect(
      (await reachPlaces(
        _acme(door: url),
        link: link,
        open: _open,
        sign: (_, _) => throw Exception('not a door address'),
        say: said.add,
        load: () async {},
      )).serial,
      1,
      reason: "a request that couldn't be made",
    );
    expect(said, ['org-reach: fallback-unsigned status=opened']);
  });

  test("nothing that isn't sealed to this device is a place: not the door's "
      "plain places, nor its Claktory's places, names and roles", () async {
    door.answer = () => (
      HttpStatus.ok,
      jsonEncode({
        'places': jsonEncode([
          {'endpoint': _hq, 'name': 'Acme HQ', 'role': 'org'},
        ]),
      }),
    );
    link.said = jsonEncode({
      'state': 'admitted',
      'places': [_hq],
      'names': {_hq: 'Acme HQ'},
      'roles': {_hq: 'org'},
      'signed_places': 'signed-but-not-sealed',
      'sealed_places': _sealed('key2', 3, const [
        OrgPlace(endpoint: _hq, name: 'Acme HQ', role: OrgRole.org),
      ]),
    });
    await expectLater(
      reach(_acme(door: door.url)),
      throwsA(isA<LinkFailure>().having((f) => f.code, 'code', 'bad_answer')),
    );
    expect(said, ['org-reach: fallback-unopened status=failed']);

    final identities = OrgIdentities(MemoryOrgIdentityStore(), reach: reach);
    await identities.keep(_acme(door: door.url));
    expect(identities.placesOf(_org), isNull);
    await identities.refresh();
    expect(identities.placesOf(_org), isNull);
  });

  test("a Claktory that doesn't say this device is admitted gives no places, "
      'and a device with no pass asks nothing', () async {
    link.said = jsonEncode({'state': 'waiting', 'sealed_places': fromStatus});
    await expectLater(
      reach(_acme()),
      throwsA(isA<LinkFailure>().having((f) => f.code, 'code', 'not_admitted')),
    );

    link.asked.clear();
    await expectLater(
      reach(_acme(door: door.url, pass: '')),
      throwsA(isA<LinkFailure>().having((f) => f.code, 'code', 'not_admitted')),
    );
    expect(link.asked, isEmpty);
    expect(door.asked, isEmpty);
  });

  test("a state this version doesn't know (a later second factor, say) "
      'says to update rather than that the device was let go', () async {
    link.said = jsonEncode({'state': 'second_factor'});
    await expectLater(
      reach(_acme()),
      throwsA(isA<LinkFailure>().having((f) => f.code, 'code', updateNeeded)),
    );
  });

  test('a refusal from its Claktory comes back as it was', () async {
    link.fails = const LinkFailure(code: 'not_admitted', message: 'gone');
    await expectLater(
      reach(_acme()),
      throwsA(isA<LinkFailure>().having((f) => f.code, 'code', 'not_admitted')),
    );
  });
}
