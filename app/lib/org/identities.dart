// The organizations this device joined (or waits to), each its own
// identity (identity.dart), kept on this device in the system's keychain
// apart from the person's own connections, one entry per organization.
import 'dart:async';
import 'dart:convert';
import 'dart:developer' as developer;

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import 'identity.dart';

/// Where identities are kept: opaque text by name. Each call throws
/// [OrgStoreFailure] when it fails.
abstract interface class OrgIdentityStore {
  /// Every entry kept, by name.
  Future<Map<String, String>> readAll();
  Future<void> put(String name, String text);
  Future<void> delete(String name);
}

class OrgStoreFailure implements Exception {
  const OrgStoreFailure(this.message);
  final String message;
  @override
  String toString() => 'OrgStoreFailure: $message';
}

/// The organizations this device holds an identity for, in the order they
/// were joined. A change is kept before it's shown. Where each one's link
/// points and which Claktories it may open are asked at each start
/// ([refresh]) and kept in memory only.
class OrgIdentities extends ChangeNotifier {
  OrgIdentities(this._store, {this.resolve, this.reach});

  final OrgIdentityStore _store;
  final _list = <OrgIdentity>[];

  /// Asks a link what it answers now (06 §B); throws when it can't say.
  Future<LinkAnswer> Function(Uri link)? resolve;

  /// Asks where [identity] may go (06 §C): the door's signed places, else
  /// its organization's Claktory's, checked against the organization's key,
  /// this device and its pass. Throws when there's none to trust.
  Future<OrgPlaces> Function(OrgIdentity identity)? reach;

  final _places = <String, OrgPlaces>{};
  final _moved = <String>{};

  /// Where the organization [org] lets this device go, as it last said this
  /// run, its own Claktory first; null until it has.
  OrgPlaces? placesOf(String org) => _places[org];

  /// Whether [org]'s link now answers for another organization: its
  /// identity is left as it was, and nothing of it is opened.
  bool linkMoved(String org) => _moved.contains(org);

  /// Why the store couldn't be read; null when it was.
  OrgStoreFailure? get readFailure => _readFailure;
  OrgStoreFailure? _readFailure;

  List<OrgIdentity> get all => List.unmodifiable(_list);

  /// An organization joined on this device just now, or opened again from
  /// its link: where its group is to show, admitted or waiting.
  Stream<OrgIdentity> get opened => _opened.stream;
  final _opened = StreamController<OrgIdentity>.broadcast();

  /// Shows [identity]'s organization: to whoever shows groups ([opened]).
  void open(OrgIdentity identity) => _opened.add(identity);

  /// The identity for the organization [org] (its key), if any.
  OrgIdentity? of(String org) =>
      _list.where((identity) => identity.org == org).firstOrNull;

  /// Reads what's kept; an entry this app can't read is left out.
  Future<void> load() async {
    final Map<String, String> kept;
    try {
      kept = await _store.readAll();
    } on OrgStoreFailure catch (failure) {
      developer.log('could not read organizations: $failure', name: 'factory');
      _readFailure = failure;
      notifyListeners();
      return;
    }
    _readFailure = null;
    _list.clear();
    // In the store's order, which is the order they were joined in.
    for (final MapEntry(:key, :value) in kept.entries) {
      final identity = OrgIdentity.decode(value);
      if (identity == null || nameFor(identity.org) != key) continue;
      _list.add(identity);
      // What an older app kept beside the four things goes now.
      if (identity.encode() != value) {
        try {
          await _store.put(key, identity.encode());
        } on OrgStoreFailure catch (failure) {
          developer.log('could not rewrite $key: $failure', name: 'factory');
        }
      }
    }
    notifyListeners();
  }

  /// Asks each organization's link where it points now, and each admitted
  /// one where it may go: at each start. A link that answers for another
  /// organization leaves its identity as it was, and marks it
  /// ([linkMoved]).
  Future<void> refresh() async {
    await Future.wait([for (final identity in all) _refresh(identity)]);
  }

  Future<void> _refresh(OrgIdentity identity) async {
    final resolve = this.resolve;
    if (resolve != null) {
      // Asks meanwhile (a new pass) wait for where the link points now.
      final resolved = Completer<void>();
      _resolving[identity.org] = resolved.future;
      try {
        final answer = await resolve(identity.link);
        if (answer.org != identity.org) {
          _moved.add(identity.org);
          _diagnose('org-resolve: moved');
          notifyListeners();
          return;
        }
        _moved.remove(identity.org);
        _diagnose('org-resolve: resolved');
        final at = _list.indexWhere((kept) => kept.org == identity.org);
        if (at >= 0) {
          _list[at] = _list[at].copyWith(answer: answer);
          notifyListeners();
        }
      } on Object catch (error) {
        // Offline, say: named by its link's host until it answers.
        _diagnose('org-resolve: failed');
        developer.log(
          'could not resolve ${identity.link}: $error',
          name: 'factory',
        );
      } finally {
        _resolving.remove(identity.org);
        resolved.complete();
      }
    }
    if (of(identity.org) case final now?) {
      await askPlaces(now, why: OrgAsk.start);
    }
  }

  /// The start's resolve of each organization's link, while it's under way.
  final _resolving = <String, Future<void>>{};

  /// The ask under way for each organization, and the pass it asks with.
  final _asking = <String, ({String pass, Future<void> done})>{};

  /// Asks again where [identity] may go: at start, when one of its
  /// Claktories turns it away, and when its pass changes ([why]). While
  /// the start's resolve of its link is under way it waits for it, so it
  /// asks where the link points now (its door); one already under way
  /// with the same pass is joined rather than asked again. What comes is
  /// kept only if it follows what came before this run
  /// ([OrgPlaces.follows]).
  Future<void> askPlaces(
    OrgIdentity identity, {
    OrgAsk why = OrgAsk.refused,
  }) async {
    final org = identity.org;
    if (_resolving[org] case final resolving?) {
      await resolving;
      // Signed out meanwhile: nothing is left to ask with.
      final now = of(org);
      if (now == null) return;
      identity = now;
    }
    final reach = this.reach;
    if (reach == null ||
        identity.state != OrgState.admitted ||
        _moved.contains(org)) {
      return;
    }
    if (_asking[org] case final asking? when asking.pass == identity.pass) {
      return asking.done;
    }
    final done = _ask(reach, identity, why);
    _asking[org] = (pass: identity.pass, done: done);
    try {
      await done;
    } finally {
      if (_asking[org]?.done == done) _asking.remove(org);
    }
  }

  Future<void> _ask(
    Future<OrgPlaces> Function(OrgIdentity identity) reach,
    OrgIdentity identity,
    OrgAsk why,
  ) async {
    final door = identity.answer.door.isNotEmpty ? 'yes' : 'no';
    _diagnose('org-ask: ${why.label} door=$door');
    final OrgPlaces places;
    try {
      places = (await reach(identity)).ordered();
    } on Object catch (error) {
      developer.log(
        'could not ask where ${identity.org} goes: $error',
        name: 'factory',
      );
      return;
    }
    if (of(identity.org)?.pass != identity.pass) return;
    if (!places.follows(_places[identity.org])) return;
    _places[identity.org] = places;
    notifyListeners();
  }

  /// Keeps [identity], in place of any for the same organization: joining
  /// it again replaces the old key and pass, so it never holds two. A key
  /// the organization let in is never replaced by another still waiting
  /// to be, unless [replacingGone]: the organization said it lets the
  /// one kept in no longer. Whether it was kept.
  Future<bool> keep(OrgIdentity identity, {bool replacingGone = false}) async {
    if (_readFailure != null) {
      throw const OrgStoreFailure(
        "This device's organizations couldn't be read, so nothing is "
        'written over them.',
      );
    }
    final before = of(identity.org);
    if (before != null &&
        before.state == OrgState.admitted &&
        identity.state == OrgState.waiting &&
        before.deviceKey != identity.deviceKey &&
        !replacingGone) {
      return false;
    }
    // Made from what was kept before the start's resolve (a new pass for
    // it): where the link points now stays.
    if (before != null &&
        !identity.answer.joinable &&
        before.answer.joinable &&
        before.link == identity.link) {
      identity = identity.copyWith(answer: before.answer);
    }
    final encoded = identity.encode();
    if (before?.encode() != encoded) {
      await _store.put(nameFor(identity.org), encoded);
    }
    final at = _list.indexWhere((kept) => kept.org == identity.org);
    if (at < 0) {
      _list.add(identity);
    } else {
      _list[at] = identity;
    }
    if (before?.deviceKey != identity.deviceKey) {
      // A new key starts over: nothing the old one was let into.
      _places.remove(identity.org);
    }
    _moved.remove(identity.org);
    notifyListeners();
    if (before?.pass != identity.pass) {
      await askPlaces(identity, why: OrgAsk.pass);
    }
    return true;
  }

  /// Forgets the organization [org] on this device: its key and pass, and
  /// where it could go.
  Future<void> forget(String org) async {
    await _store.delete(nameFor(org));
    _list.removeWhere((identity) => identity.org == org);
    _places.remove(org);
    _moved.remove(org);
    notifyListeners();
  }

  @override
  void dispose() {
    unawaited(_opened.close());
    super.dispose();
  }

  /// The name an organization's identity is kept under: its key's hash,
  /// short enough for every platform's store.
  static String nameFor(String org) =>
      'org-${sha256.convert(utf8.encode(org)).toString().substring(0, 28)}';
}

/// The system keychain, through the native side (`factory/org-identities`,
/// OrgIdentities.swift): this device only, never synchronized or backed
/// up. Its entries are named; an index entry lists them.
class DeviceOrgIdentityStore implements OrgIdentityStore {
  static const _channel = MethodChannel('factory/org-identities');
  static const _index = 'index';

  static Future<T> _call<T>(Future<T> Function() call) async {
    try {
      return await call();
    } on PlatformException catch (error) {
      throw OrgStoreFailure(error.message ?? error.code);
    } on MissingPluginException {
      throw const OrgStoreFailure(
        "This device can't keep an organization's sign-in yet.",
      );
    }
  }

  Future<String?> _get(String name) => _call(() async {
    final bytes = await _channel.invokeMethod<Uint8List>('get', {'name': name});
    return bytes == null ? null : utf8.decode(bytes);
  });

  Future<void> _put(String name, String text) => _call(
    () => _channel.invokeMethod<void>('put', {
      'name': name,
      'bytes': Uint8List.fromList(utf8.encode(text)),
    }),
  );

  Future<List<String>> _names() async {
    final text = await _get(_index);
    if (text == null) return [];
    final Object? names;
    try {
      names = jsonDecode(text);
    } on FormatException {
      throw const OrgStoreFailure(
        "This device's list of organizations is unreadable.",
      );
    }
    return [
      for (final name in names is List ? names : const [])
        if (name is String) name,
    ];
  }

  @override
  Future<Map<String, String>> readAll() async => {
    for (final name in await _names()) name: ?await _get(name),
  };

  @override
  Future<void> put(String name, String text) async {
    final names = await _names();
    await _put(name, text);
    if (!names.contains(name)) await _put(_index, jsonEncode([...names, name]));
  }

  @override
  Future<void> delete(String name) async {
    final names = await _names();
    await _call(() => _channel.invokeMethod<void>('delete', {'name': name}));
    if (names.contains(name)) {
      await _put(_index, jsonEncode([...names]..remove(name)));
    }
  }
}

/// Identities kept in memory, for tests.
class MemoryOrgIdentityStore implements OrgIdentityStore {
  final kept = <String, String>{};
  OrgStoreFailure? readFails;
  OrgStoreFailure? writeFails;

  @override
  Future<Map<String, String>> readAll() async {
    if (readFails case final failure?) throw failure;
    return Map.of(kept);
  }

  @override
  Future<void> put(String name, String text) async {
    if (writeFails case final failure?) throw failure;
    kept[name] = text;
  }

  @override
  Future<void> delete(String name) async {
    if (writeFails case final failure?) throw failure;
    kept.remove(name);
  }
}

/// Why where an organization lets this device go is asked.
enum OrgAsk {
  start('refresh'),
  pass('pass'),
  refused('refused'),

  /// It let this device in but gave its person no Claktory yet.
  empty('empty');

  const OrgAsk(this.label);

  /// As a Debug build's diagnostic line names it.
  final String label;
}

/// One of the fixed lines a Debug build prints for QA to count: which way
/// an organization's places were asked, never a value.
void _diagnose(String line) {
  if (kDebugMode) debugPrint(line);
}
