// Joining an organization: the nonce binds Google's token to this
// device's new key, the organization's answer is kept only when it admits
// (with a pass that checks out) or keeps the device waiting, a waiting
// device asks again with the same key, and nothing from the sign-in is
// kept.
import 'dart:convert';
import 'dart:io';

import 'package:factory_app/org/enroll.dart';
import 'package:factory_app/org/google_sign_in.dart';
import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/org_reach.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';

class _Link implements OrgLink {
  var keys = 0;
  final asked =
      <({String method, Map body, String key, String? ticket, String? pass})>[];
  String Function(String method, Map body) answer = (_, _) => '{}';
  LinkFailure? fails;
  var passGood = true;

  @override
  String newDeviceKey() => 'key${++keys}';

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
  }) async {
    final json = jsonDecode(body) as Map;
    asked.add((
      method: method,
      body: json,
      key: deviceKey,
      ticket: ticket,
      pass: pass,
    ));
    if (fails case final failure?) throw failure;
    return this.answer(method, json);
  }

  @override
  bool passHolds(String pass, String org, String deviceKey) =>
      passGood && pass == 'pass-for-$deviceKey' && org == 'b3JnLWFjbWU';
}

/// Places as the organization's Claktory seals them for [deviceKey], in
/// this test's stand-in for the seal: what [_open] opens for that key alone.
String _sealed(String deviceKey, List<OrgPlace> places) =>
    'sealed-for-$deviceKey:${jsonEncode([
      for (final place in places) [place.endpoint, place.name, place.role.name],
    ])}';

OrgPlaces? _open(String sealed, OrgIdentity identity) {
  final prefix = 'sealed-for-${identity.deviceKey}:';
  if (!sealed.startsWith(prefix)) return null;
  return OrgPlaces(
    serial: 1,
    iat: 1,
    person: 'ana@acme.com',
    places: [
      for (final [endpoint as String, name as String, role as String]
          in jsonDecode(sealed.substring(prefix.length)) as List)
        OrgPlace(
          endpoint: endpoint,
          name: name,
          role: OrgRole.values.byName(role),
        ),
    ],
  );
}

LinkAnswer _acme({String door = ''}) => LinkAnswer(
  link: Uri.parse('https://acme.claktory.com'),
  name: 'Acme',
  org: 'b3JnLWFjbWU',
  enroll: 'ab' * 32,
  door: door,
  google: const {
    'apple': 'apple.apps.googleusercontent.com',
    'android_web': 'web.apps.googleusercontent.com',
    'desktop': 'desktop.apps.googleusercontent.com',
    'desktop_secret': 'desktop-secret',
  },
);

void main() {
  late _Link link;
  late MemoryOrgIdentityStore store;
  late OrgIdentities identities;
  late List<({GoogleClient client, String nonce})> signIns;
  Object? signInThrows;
  String? ticketAsked;

  Enrollment enrollment() => Enrollment(
    link: link,
    identities: identities,
    deviceName: "Ana's MacBook",
    platform: 'macos',
    signIn: (client, {required nonce, loginHint}) async {
      signIns.add((client: client, nonce: nonce));
      if (signInThrows case final error?) throw error;
      return 'the.id.token';
    },
    ticket: (answer, body) async {
      ticketAsked = jsonEncode(body);
      return 'door-ticket';
    },
  );

  setUp(() async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    link = _Link();
    store = MemoryOrgIdentityStore();
    identities = OrgIdentities(
      store,
      reach: (identity) =>
          reachPlaces(identity, link: link, open: _open, load: () async {}),
    );
    await identities.load();
    signIns = [];
    signInThrows = null;
    ticketAsked = null;
  });
  tearDown(() => debugDefaultTargetPlatformOverride = null);

  test("admitted: the token is bound to this device's new key, the identity "
      'kept with its pass, nothing of the sign-in, and where it may go asked '
      'once it is', () async {
    link.answer = (method, body) => jsonEncode({
      'state': 'admitted',
      'email': 'ana@acme.com',
      'pass': 'pass-for-key1',
      'sealed_places': _sealed('key1', const [
        OrgPlace(endpoint: 'cd', name: 'Sales'),
      ]),
    });
    final joined = await enrollment().join(_acme());
    expect(joined, isA<Admitted>());

    expect(signIns.single.client.clientId, 'apple.apps.googleusercontent.com');
    final asked = link.asked.first;
    expect(asked.method, 'org.enroll');
    expect(asked.key, 'key1');
    expect(asked.ticket, isNull, reason: 'no door');
    expect(asked.body['id_token'], 'the.id.token');
    expect(asked.body['device_name'], "Ana's MacBook");
    expect(asked.body['platform'], 'macos');
    expect(
      signIns.single.nonce,
      enrollNonce(
        org: 'b3JnLWFjbWU',
        endpointHex: 'endpoint-of-key1',
        salt: asked.body['nonce_salt'] as String,
      ),
    );

    final kept = identities.of('b3JnLWFjbWU')!;
    expect(kept.state, OrgState.admitted);
    expect(kept.deviceKey, 'key1');
    expect(kept.email, 'ana@acme.com');
    expect(kept.pass, 'pass-for-key1');
    expect(link.asked.map((asked) => asked.method), [
      'org.enroll',
      'org.status',
    ]);
    expect(identities.placesOf('b3JnLWFjbWU')!.places, const [
      OrgPlace(endpoint: 'cd', name: 'Sales'),
    ]);
    expect(store.kept.values.single, isNot(contains('the.id.token')));
    expect(store.kept.values.single, isNot(contains('Sales')));
  });

  test("where it may go: the organization's own Claktory first, as its "
      'roles say', () async {
    link.answer = (method, body) => jsonEncode({
      'state': 'admitted',
      'pass': 'pass-for-key1',
      'sealed_places': _sealed('key1', const [
        OrgPlace(endpoint: 'cd', name: 'Sales'),
        OrgPlace(endpoint: 'ef', name: 'Acme HQ', role: OrgRole.org),
      ]),
    });
    await enrollment().join(_acme());
    expect(identities.placesOf('b3JnLWFjbWU')!.places, const [
      OrgPlace(endpoint: 'ef', name: 'Acme HQ', role: OrgRole.org),
      OrgPlace(endpoint: 'cd', name: 'Sales'),
    ]);
  });

  test(
    "a pass that doesn't check out is a refusal, and nothing is kept",
    () async {
      link
        ..passGood = false
        ..answer = (_, _) =>
            jsonEncode({'state': 'admitted', 'pass': 'pass-for-key1'});
      final joined = await enrollment().join(_acme());
      expect(joined, isA<Refused>().having((r) => r.code, 'code', 'bad_pass'));
      expect(store.kept, isEmpty);
    },
  );

  test('waiting: kept with its key, then asked again with the same key and '
      'no new sign-in, until it is allowed', () async {
    link.answer = (method, body) => method == 'org.enroll'
        ? jsonEncode({'state': 'waiting', 'email': 'ana@acme.com'})
        : jsonEncode({
            'state': 'admitted',
            'pass': 'pass-for-key1',
            'sealed_places': _sealed('key1', const [
              OrgPlace(endpoint: 'cd', name: 'Sales'),
            ]),
          });
    final joined = await enrollment().join(_acme());
    expect(joined, isA<Waiting>());
    final waiting = identities.of('b3JnLWFjbWU')!;
    expect(waiting.state, OrgState.waiting);
    expect(waiting.pass, isEmpty);

    final again = await enrollment().status(waiting);
    expect(again, isA<Admitted>());
    expect(link.asked.last.method, 'org.status');
    expect(link.asked.last.key, 'key1');
    expect(signIns, hasLength(1));
    expect(identities.of('b3JnLWFjbWU')!.state, OrgState.admitted);
    expect(identities.all, hasLength(1));
  });

  test('a step this version doesn\'t know (a later second factor, say) '
      'says to update, and keeps the device waiting with its key, so the '
      'updated app carries on', () async {
    link.answer = (_, _) =>
        jsonEncode({'state': 'second_factor', 'email': 'ana@acme.com'});
    final joined = await enrollment().join(_acme());
    expect(joined, isA<Refused>().having((r) => r.code, 'code', updateNeeded));
    final kept = identities.of('b3JnLWFjbWU')!;
    expect(kept.state, OrgState.waiting);
    expect(kept.deviceKey, 'key1');
    expect(kept.pass, isEmpty);
    final again = await enrollment().status(kept);
    expect(again, isA<Refused>().having((r) => r.code, 'code', updateNeeded));
    expect(signIns, hasLength(1));
  });

  group('joining again while a key is let in', () {
    Future<void> admitKey1() async {
      link.answer = (method, body) => jsonEncode({
        'state': 'admitted',
        'pass': 'pass-for-key1',
        'sealed_places': _sealed('key1', const []),
      });
      await enrollment().join(_acme());
      signIns.clear();
      link.asked.clear();
    }

    test('keeps that key while the organization still lets it in: no new '
        'key, no Google sign-in', () async {
      await admitKey1();
      final joined = await enrollment().join(_acme());
      expect(joined, isA<Admitted>());
      expect(signIns, isEmpty);
      expect(link.asked.first.method, 'org.status');
      expect(link.asked.first.key, 'key1');
      expect(
        link.asked.map((asked) => asked.method),
        isNot(contains('org.enroll')),
      );
      expect(identities.of('b3JnLWFjbWU')!.deviceKey, 'key1');
    });

    test('makes no new key while the organization can\'t say', () async {
      await admitKey1();
      link.fails = const LinkFailure(code: 'unreachable', unreachable: true);
      final joined = await enrollment().join(_acme());
      expect(
        joined,
        isA<Refused>().having((r) => r.code, 'code', 'unreachable'),
      );
      expect(signIns, isEmpty);
      expect(identities.of('b3JnLWFjbWU')!.deviceKey, 'key1');
      expect(identities.of('b3JnLWFjbWU')!.pass, 'pass-for-key1');
    });

    test('makes a new key once the organization says the kept one is gone, '
        'and keeps it waiting in its place', () async {
      await admitKey1();
      link.answer = (method, body) => method == 'org.status'
          ? jsonEncode({'state': 'refused', 'error': 'revoked'})
          : jsonEncode({'state': 'waiting'});
      final joined = await enrollment().join(_acme());
      expect(joined, isA<Waiting>());
      expect(signIns, hasLength(1));
      final kept = identities.of('b3JnLWFjbWU')!;
      expect(kept.deviceKey, 'key2');
      expect(kept.state, OrgState.waiting);
    });

    test('a key still waiting never takes the place of one let in', () async {
      await admitKey1();
      final kept = await identities.keep(
        OrgIdentity(answer: _acme(), deviceKey: 'key2'),
      );
      expect(kept, isFalse);
      expect(identities.of('b3JnLWFjbWU')!.deviceKey, 'key1');
      expect(identities.of('b3JnLWFjbWU')!.pass, 'pass-for-key1');
      expect(store.kept.values.single, contains('key1'));
    });
  });

  test('a refusal says its code, and nothing is kept', () async {
    link.fails = const LinkFailure(code: 'not_admitted', message: 'no');
    final joined = await enrollment().join(_acme());
    expect(
      joined,
      isA<Refused>().having((r) => r.code, 'code', 'not_admitted'),
    );
    expect(store.kept, isEmpty);
  });

  test("closing Google's sheet changes nothing", () async {
    signInThrows = const SignInCancelled();
    await expectLater(
      enrollment().join(_acme()),
      throwsA(isA<SignInCancelled>()),
    );
    expect(link.asked, isEmpty);
    expect(store.kept, isEmpty);
  });

  test(
    "with a door, its ticket comes first and goes with the request",
    () async {
      link.answer = (_, _) => jsonEncode({'state': 'waiting'});
      await enrollment().join(_acme(door: 'https://door.claktory.com/door/'));
      expect(jsonDecode(ticketAsked!), {
        'id_token': 'the.id.token',
        'endpoint': 'endpoint-of-key1',
        'nonce_salt': link.asked.single.body['nonce_salt'],
      });
      expect(link.asked.single.ticket, 'door-ticket');
    },
  );

  test("each platform signs in as the organization's client for it: Apple's "
      "on a Mac, the desktop client's, with its secret, on Android and "
      'Windows', () async {
    link.answer = (_, _) => jsonEncode({'state': 'waiting'});
    await enrollment().join(_acme());
    debugDefaultTargetPlatformOverride = TargetPlatform.android;
    await enrollment().join(_acme());
    debugDefaultTargetPlatformOverride = TargetPlatform.windows;
    await enrollment().join(_acme());
    expect(signIns.map((s) => (s.client.clientId, s.client.clientSecret)), [
      ('apple.apps.googleusercontent.com', null),
      ('desktop.apps.googleusercontent.com', 'desktop-secret'),
      ('desktop.apps.googleusercontent.com', 'desktop-secret'),
    ]);
  });

  test("what's an organization's link", () {
    expect(
      orgLinkFrom('acme.claktory.com').toString(),
      'https://acme.claktory.com',
    );
    expect(
      orgLinkFrom(' https://claktory.acme.com/join ').toString(),
      'https://claktory.acme.com/join',
    );
    expect(
      orgLinkFrom('http://acme.claktory.com'),
      isNull,
      reason: 'https only',
    );
    expect(
      orgLinkFrom('http://acme.claktory.com', release: false),
      isNull,
      reason: 'http only to this machine, even in a test build',
    );
    expect(orgLinkFrom('factory://?t=abc&e=ff'), isNull);
    expect(orgLinkFrom('ABCD-1234'), isNull);
    expect(orgLinkFrom('https://ana@acme.com'), isNull);
  });

  test('pasted words give their first link to an organization on '
      'claktory.com', () {
    expect(
      orgLinkFrom(
        'Join Acme on Claktory: open https://acme.claktory.com/join and sign '
        'in with your acme.com Google account.',
      ).toString(),
      'https://acme.claktory.com/join',
    );
    expect(
      orgLinkFrom(
        'Your acme.com account works at (https://www.claktory.com) or '
        '"https://acme.claktory.com/join", then https://globex.claktory.com.',
      ).toString(),
      'https://acme.claktory.com/join',
      reason: 'a plain domain, a reserved name and the brackets passed over',
    );
    expect(
      orgLinkFrom('Open acme.claktory.com\nthen globex.claktory.com.')
          .toString(),
      'https://acme.claktory.com',
    );
    expect(
      orgLinkFrom('Open globex.claktory.com\nthen acme.claktory.com.')
          .toString(),
      'https://globex.claktory.com',
    );
    expect(
      orgLinkFrom(
        'See https://example.com/join or claktory.acme.com, e.g. now',
      ),
      isNull,
      reason: 'no organization on claktory.com among the words',
    );
    expect(
      orgLinkFrom('Open http://acme.claktory.com/join to join'),
      isNull,
      reason: 'https only, as for a link on its own',
    );
    expect(
      orgLinkFrom(
        'Open https://ana@acme.claktory.com/join or '
        'https://acme.claktory.com.evil.example/join',
      ),
      isNull,
    );
  });

  test("a test build's stand-in organization on this machine answers over "
      'http; a release build asks it nothing', () async {
    for (final text in [
      'http://127.0.0.1:7600/',
      'http://localhost:7600',
      'http://[::1]:7600/join',
    ]) {
      expect(orgLinkFrom(text, release: false), isNotNull, reason: text);
      expect(orgLinkFrom(text, release: true), isNull, reason: text);
    }

    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    var asked = 0;
    server.listen((request) {
      asked++;
      request.response
        ..headers.contentType = ContentType.json
        ..write(
          jsonEncode({
            'v': 1,
            'org': 'b3JnLWFjbWU',
            'enroll': 'ab' * 32,
            'name': 'Acme',
            'google': {'desktop': 'desktop.apps.googleusercontent.com'},
          }),
        )
        ..close();
    });
    final standIn = Uri.parse('http://127.0.0.1:${server.port}/');

    await expectLater(
      lookUpOrg(standIn, release: true),
      throwsA(isA<LinkFailure>().having((f) => f.code, 'code', 'not_org')),
    );
    expect(asked, 0);

    final answer = await lookUpOrg(standIn, release: false);
    expect(answer.name, 'Acme');
    expect(answer.shownDomain, '127.0.0.1');
    expect(asked, 1);
  });

  test("the door's ticket is held to the link's rule: a release build asks "
      'only over https, a test build also asks its stand-in on this machine '
      'over http, never another host', () async {
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    final asked = <String>[];
    server.listen((request) async {
      asked.add('${request.method} ${request.uri.path}');
      await utf8.decoder.bind(request).join();
      request.response
        ..headers.contentType = ContentType.json
        ..write(jsonEncode({'ticket': 't1'}))
        ..close();
    });
    LinkAnswer at(String door) =>
        LinkAnswer(link: Uri.parse('https://acme.claktory.com/'), door: door);
    final standIn = at('http://127.0.0.1:${server.port}/');
    Matcher refused = throwsA(
      isA<LinkFailure>().having((f) => f.code, 'code', 'error'),
    );

    await expectLater(doorTicket(standIn, const {}, release: true), refused);
    await expectLater(
      doorTicket(at('http://door.example.com/'), const {}, release: false),
      refused,
    );
    expect(asked, isEmpty);

    expect(await doorTicket(standIn, const {'a': 1}, release: false), 't1');
    expect(asked, ['POST /v1/ticket']);
  });
}
