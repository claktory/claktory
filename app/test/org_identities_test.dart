// The organizations a device holds an identity for: four things each and
// nothing more (an older app's extras dropped on reading), one per
// organization (joining again replaces its key and pass), kept before
// shown, read back in the order they were joined, nothing written over a
// store that couldn't be read; where each may go asked and kept in memory
// only, and a link that now answers for another organization opening
// nothing.
import 'dart:async';
import 'dart:convert';

import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/identity.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// A pass naming [person], as far as passPerson reads one.
String _pass(String person) =>
    '${base64Url.encode(utf8.encode(jsonEncode({'person': person}))).replaceAll('=', '')}.sig';

OrgIdentity acme({
  String key = 'k1',
  OrgState state = OrgState.admitted,
  String org = 'b3JnLWFjbWU',
}) => OrgIdentity(
  answer: LinkAnswer(
    link: Uri.parse('https://acme.claktory.com'),
    name: 'Acme',
    org: org,
    enroll: 'ab' * 32,
  ),
  deviceKey: key,
  pass: state == OrgState.admitted ? _pass('ana@acme.com') : '',
);

const _sales = OrgPlace(endpoint: 'cd', name: 'Sales');
const _admin = OrgPlace(endpoint: 'ef', name: 'Acme', role: OrgRole.org);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('kept: the four things and nothing else', () {
    final identity = acme();
    expect(jsonDecode(identity.encode()), {
      'kind': 'org',
      'org': 'b3JnLWFjbWU',
      'link': 'https://acme.claktory.com',
      'device_key': 'k1',
      'pass': _pass('ana@acme.com'),
    });
    final kept = OrgIdentity.decode(identity.encode())!;
    expect(kept.org, 'b3JnLWFjbWU');
    expect(kept.link, Uri.parse('https://acme.claktory.com'));
    expect(kept.deviceKey, 'k1');
    expect(kept.state, OrgState.admitted);
    expect(kept.email, 'ana@acme.com', reason: "the pass's person");
    // Named by its link's host until the link answers again.
    expect(kept.answer.shownName, 'acme.claktory.com');
    expect(OrgIdentity.decode('not json'), isNull);
    expect(OrgIdentity.decode('{"kind":"personal"}'), isNull);
  });

  test('waiting: no pass is kept, and it reads back waiting', () {
    final waiting = acme(state: OrgState.waiting);
    expect(jsonDecode(waiting.encode()), isNot(contains('pass')));
    expect(OrgIdentity.decode(waiting.encode())!.state, OrgState.waiting);
  });

  test(
    "what an older app kept beside the four things goes when it's read",
    () async {
      final store = MemoryOrgIdentityStore();
      final name = OrgIdentities.nameFor('b3JnLWFjbWU');
      store.kept[name] = jsonEncode({
        'kind': 'org',
        'answer': {
          'v': 1,
          'link': 'https://acme.claktory.com',
          'name': 'Acme',
          'org': 'b3JnLWFjbWU',
          'enroll': 'ab' * 32,
          'google': {'apple': 'x'},
        },
        'email': 'ana@acme.com',
        'device_key': 'k1',
        'state': 'admitted',
        'joined_ms': 5,
        'pass': 'p',
        'places': [
          {'endpoint': 'cd', 'name': 'Sales'},
        ],
      });
      final identities = OrgIdentities(store);
      await identities.load();
      expect(identities.all.single.deviceKey, 'k1');
      expect(jsonDecode(store.kept[name]!), {
        'kind': 'org',
        'org': 'b3JnLWFjbWU',
        'link': 'https://acme.claktory.com',
        'device_key': 'k1',
        'pass': 'p',
      });
    },
  );

  test('where it may go is asked once kept, kept in memory only, its own '
      'Claktory first', () async {
    final store = MemoryOrgIdentityStore();
    var asked = 0;
    final identities = OrgIdentities(
      store,
      reach: (identity) async {
        asked++;
        return const OrgPlaces(
          serial: 7,
          iat: 100,
          person: 'ana@acme.com',
          places: [_sales, _admin],
        );
      },
    );
    await identities.load();
    await identities.keep(acme());
    expect(identities.placesOf(acme().org)!.places, [_admin, _sales]);
    expect(store.kept.values.single, isNot(contains('Sales')));
    expect(asked, 1);
  });

  test('a waiting identity asks nowhere; an answer older than one seen, '
      'or the same one saying other places, is refused', () async {
    var answer = const OrgPlaces(
      serial: 9,
      iat: 100,
      person: '',
      places: [_sales],
    );
    final identities = OrgIdentities(
      MemoryOrgIdentityStore(),
      reach: (identity) async => answer,
    );
    String? shown() =>
        identities.placesOf(acme().org)?.places.map((p) => p.name).join(', ');
    Future<String?> after(OrgPlaces next) async {
      answer = next;
      await identities.askPlaces(identities.all.single);
      return shown();
    }

    await identities.load();
    await identities.keep(acme(state: OrgState.waiting));
    expect(identities.placesOf(acme().org), isNull);
    await identities.keep(acme());
    expect(shown(), 'Sales');

    OrgPlaces at(int serial, int iat, List<OrgPlace> places) =>
        OrgPlaces(serial: serial, iat: iat, person: '', places: places);
    expect(await after(at(4, 200, [_admin])), 'Sales', reason: 'older serial');
    expect(await after(at(9, 50, [_admin])), 'Sales', reason: 'older iat');
    expect(await after(at(9, 100, [_admin])), 'Sales', reason: 'a replay');
    expect(await after(at(9, 100, [_sales])), 'Sales');
    expect(await after(at(9, 101, [_admin])), 'Acme', reason: 'newer iat');
    expect(await after(at(10, 101, [_sales])), 'Sales', reason: 'newer serial');
  });

  test("at start the link is asked again; one that answers for another "
      'organization leaves the identity as it was and opens nothing', () async {
    final store = MemoryOrgIdentityStore();
    store.kept[OrgIdentities.nameFor(acme().org)] = acme().encode();
    var answerFor = acme().org;
    var reached = 0;
    final identities = OrgIdentities(
      store,
      resolve: (link) async => LinkAnswer(
        link: link,
        name: 'Acme',
        domain: 'claktory.com',
        org: answerFor,
        enroll: 'ab' * 32,
      ),
      reach: (identity) async {
        reached++;
        return const OrgPlaces(serial: 1, person: '', places: [_sales]);
      },
    );
    await identities.load();
    await identities.refresh();
    expect(identities.all.single.answer.shownName, 'Acme');
    expect(identities.placesOf(acme().org), isNotNull);
    expect(reached, 1);

    answerFor = 'b3JnLW90aGVy';
    final again = OrgIdentities(
      store,
      resolve: identities.resolve,
      reach: identities.reach,
    );
    await again.load();
    final before = store.kept.values.single;
    await again.refresh();
    expect(again.linkMoved(acme().org), isTrue);
    expect(again.placesOf(acme().org), isNull);
    expect(again.all.single.answer.shownName, 'acme.claktory.com');
    expect(store.kept.values.single, before);
    expect(reached, 1);
  });

  group('at start', () {
    late List<String> printed;
    late DebugPrintCallback before;
    setUp(() {
      printed = [];
      before = debugPrint;
      debugPrint = (message, {wrapWidth}) => printed.add(message ?? '');
    });
    tearDown(() => debugPrint = before);

    /// Acme as this device kept it, its link answering with a door once
    /// [answered] completes; what each ask was given.
    Future<(OrgIdentities, Completer<void>, List<OrgIdentity>)>
    started() async {
      final store = MemoryOrgIdentityStore();
      store.kept[OrgIdentities.nameFor(acme().org)] = acme().encode();
      final answered = Completer<void>();
      final asked = <OrgIdentity>[];
      final identities = OrgIdentities(
        store,
        resolve: (link) async {
          await answered.future;
          return LinkAnswer(
            link: link,
            name: 'Acme',
            org: acme().org,
            enroll: 'ab' * 32,
            door: 'https://door.acme.example/',
          );
        },
        reach: (identity) async {
          asked.add(identity);
          return const OrgPlaces(
            serial: 1,
            iat: 1,
            person: '',
            places: [_sales],
          );
        },
      );
      await identities.load();
      return (identities, answered, asked);
    }

    test('the link is asked again first, and where it may go asked once, '
        'at its door', () async {
      final (identities, answered, asked) = await started();
      final refreshed = identities.refresh();
      await pumpEventQueue();
      expect(asked, isEmpty, reason: 'not before the link answers');
      answered.complete();
      await refreshed;
      expect(asked, hasLength(1));
      expect(asked.single.answer.door, 'https://door.acme.example/');
      expect(identities.placesOf(acme().org)!.places, [_sales]);
      expect(printed, ['org-resolve: resolved', 'org-ask: refresh door=yes']);
    });

    test('a new pass while the link is asked waits for it, and is one ask '
        'with the start\'s, at the door', () async {
      final (identities, answered, asked) = await started();
      final kept = identities.all.single;
      final refreshed = identities.refresh();
      final passed = identities.keep(
        kept.copyWith(pass: '${_pass('ana@acme.com')}x'),
      );
      await pumpEventQueue();
      expect(asked, isEmpty);
      answered.complete();
      await Future.wait([refreshed, passed]);
      expect(asked, hasLength(1));
      expect(asked.single.answer.door, 'https://door.acme.example/');
      expect(asked.single.pass, endsWith('x'));
      expect(identities.all.single.answer.door, 'https://door.acme.example/');
      expect(printed, ['org-resolve: resolved', 'org-ask: refresh door=yes']);
    });

    test('signing out while the link is asked asks nothing after', () async {
      final (identities, answered, asked) = await started();
      final kept = identities.all.single;
      final refreshed = identities.refresh();
      final passed = identities.keep(
        kept.copyWith(pass: '${_pass('ana@acme.com')}x'),
      );
      await pumpEventQueue();
      await identities.forget(acme().org);
      answered.complete();
      await Future.wait([refreshed, passed]);
      expect(asked, isEmpty);
      expect(identities.placesOf(acme().org), isNull);
      expect(printed, ['org-resolve: resolved']);
    });

    test("a link that can't be asked says so, and where it may go is "
        'asked with what was kept', () async {
      final store = MemoryOrgIdentityStore();
      store.kept[OrgIdentities.nameFor(acme().org)] = acme().encode();
      final identities = OrgIdentities(
        store,
        resolve: (link) async => throw const FormatException('offline'),
        reach: (identity) async =>
            const OrgPlaces(serial: 1, person: '', places: [_sales]),
      );
      await identities.load();
      await identities.refresh();
      expect(printed, ['org-resolve: failed', 'org-ask: refresh door=no']);
    });
  });

  test('one identity per organization: joining again replaces its key and '
      'pass', () async {
    final store = MemoryOrgIdentityStore();
    final identities = OrgIdentities(store);
    await identities.load();
    await identities.keep(acme(key: 'k1'));
    await identities.keep(acme(key: 'k2'));
    expect(identities.all.map((identity) => identity.deviceKey), ['k2']);
    expect(store.kept, hasLength(1));
    expect(store.kept.values.single, isNot(contains('k1')));

    await identities.forget(acme().org);
    expect(identities.all, isEmpty);
    expect(store.kept, isEmpty);
  });

  test('read back in the order they were kept, leaving out what this '
      "app can't read", () async {
    final store = MemoryOrgIdentityStore();
    final earlier = acme(org: 'b3JnLWVhcmxpZXI');
    final later = acme(org: 'b3JnLWxhdGVy');
    store.kept[OrgIdentities.nameFor(earlier.org)] = earlier.encode();
    store.kept[OrgIdentities.nameFor(later.org)] = later.encode();
    store.kept['org-garbage'] = 'nonsense';
    // Kept under another organization's name: not trusted as it.
    store.kept[OrgIdentities.nameFor('b3JnLW90aGVy')] = acme().encode();
    final identities = OrgIdentities(store);
    await identities.load();
    expect(identities.all.map((identity) => identity.org), [
      earlier.org,
      later.org,
    ]);
  });

  test("a store that couldn't be read is never written over", () async {
    final store = MemoryOrgIdentityStore()
      ..readFails = const OrgStoreFailure('locked');
    final identities = OrgIdentities(store);
    await identities.load();
    expect(identities.readFailure, isNotNull);
    await expectLater(identities.keep(acme()), throwsA(isA<OrgStoreFailure>()));
    expect(store.kept, isEmpty);
  });

  group('on the device', () {
    const channel = MethodChannel('factory/org-identities');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    late Map<String, String> native;
    setUp(() {
      native = {};
      messenger.setMockMethodCallHandler(channel, (call) async {
        final args = call.arguments as Map;
        final name = args['name'] as String;
        switch (call.method) {
          case 'put':
            native[name] = utf8.decode(args['bytes'] as Uint8List);
          case 'get':
            final text = native[name];
            return text == null ? null : Uint8List.fromList(utf8.encode(text));
          case 'delete':
            native.remove(name);
        }
        return null;
      });
    });
    tearDown(() => messenger.setMockMethodCallHandler(channel, null));

    test('each organization is an entry of its own, listed by an index, and '
        'read back after a restart', () async {
      final identities = OrgIdentities(DeviceOrgIdentityStore());
      await identities.load();
      expect(identities.readFailure, isNull);
      await identities.keep(acme());
      await identities.keep(acme(org: 'b3JnLWJldGE'));
      expect(native.keys, hasLength(3));
      expect(jsonDecode(native['index']!), hasLength(2));

      final again = OrgIdentities(DeviceOrgIdentityStore());
      await again.load();
      expect(again.all, hasLength(2));

      await again.forget(acme().org);
      expect(jsonDecode(native['index']!), [
        OrgIdentities.nameFor('b3JnLWJldGE'),
      ]);
      expect(native.keys, hasLength(2));
    });
  });
}
