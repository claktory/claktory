import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/foundation.dart' show kDebugMode;

import 'org/enroll.dart' show LinkFailure, OrgLink, updateNeeded;
import 'org/identity.dart';
import 'tunnel/api/link.dart' as rust;
import 'tunnel_client.dart' show RustTunnels;

/// [sealed], places an organization signed for [identity] and sealed to
/// its device key, unsealed with that key and opened with the
/// organization's key the device keeps, for its pass; null when they
/// aren't (sealed to another device, another organization's or person's,
/// older than the pass, or not sealed or signed at all).
typedef OpenPlaces = OrgPlaces? Function(String sealed, OrgIdentity identity);

/// The most a door's reach answer may be, in bytes: the most sealed places
/// and room for the JSON around them.
const mostReachAnswer = 257 * 1024;

/// The request that asks [door] where the device [deviceKey] may go,
/// signed with its endpoint key.
typedef SignReach = rust.OrgReachRequest Function(
  String deviceKey,
  String door,
);

/// How asking where a device may go went, door first: what Debug builds
/// say on stderr ([sayReach]), a fixed label and nothing of the answers.
enum ReachOutcome {
  /// The door's places opened.
  door('door'),

  /// The organization's link named no door.
  noDoor('fallback-no-door'),

  /// The door doesn't know this device (404).
  unknown('fallback-404'),

  /// The door answered something else: another status, or a body that
  /// isn't a reach answer.
  refused('fallback-refused'),

  /// The door couldn't be reached.
  unreachable('fallback-unreachable'),

  /// The door's places didn't open for this device.
  unopened('fallback-unopened'),

  /// The request to the door couldn't be made (its address refused).
  unsigned('fallback-unsigned');

  const ReachOutcome(this.label);
  final String label;
}

/// Says how an ask went, in a line of fixed words.
typedef SayReach = void Function(String line);

/// [line] on stderr, in Debug builds only.
void sayReach(String line) {
  if (kDebugMode) stderr.writeln(line);
}

/// Where [identity] may go, as its organization signed it: asked of its
/// door (`v1/reach`, 06 §C), else of its Claktory (`org.status`) when the
/// door has none or can't be reached. Either answer is opened the same
/// way ([open]): nothing that isn't sealed to this device and signed by
/// its organization is ever taken. Throws [LinkFailure] when
/// neither gives places that open. Each ask is said ([say]): its
/// [ReachOutcome], and after a fallback whether `org.status` gave places
/// that opened.
Future<OrgPlaces> reachPlaces(
  OrgIdentity identity, {
  required OrgLink link,
  OpenPlaces open = openPlaces,
  SignReach sign = signReach,
  SayReach say = sayReach,
  Future<void> Function() load = RustTunnels.load,
  HttpClient? client,
}) async {
  if (identity.pass.isEmpty) throw const LinkFailure(code: 'not_admitted');
  // Signing the door's request and opening places both call into the
  // app's Rust at once, which the first ask after a start may come before.
  await load();
  var outcome = ReachOutcome.noDoor;
  if (identity.answer.door.isNotEmpty) {
    try {
      final text = await _askDoor(identity, sign, client);
      if (text == null) {
        outcome = ReachOutcome.unknown;
      } else if (open(text, identity) case final places?) {
        say('org-reach: ${ReachOutcome.door.label}');
        return places;
      } else {
        outcome = ReachOutcome.unopened;
      }
    } on LinkFailure catch (failure) {
      // Its Claktory answers the same places.
      outcome = switch (failure.code) {
        'unreachable' => ReachOutcome.unreachable,
        'unsigned' => ReachOutcome.unsigned,
        _ => ReachOutcome.refused,
      };
    }
  }
  try {
    final places = await _askStatus(identity, link, open);
    say('org-reach: ${outcome.label} status=opened');
    return places;
  } catch (_) {
    say('org-reach: ${outcome.label} status=failed');
    rethrow;
  }
}

/// [identity]'s places as its organization's Claktory answers
/// `org.status`, sealed to this device.
Future<OrgPlaces> _askStatus(
  OrgIdentity identity,
  OrgLink link,
  OpenPlaces open,
) async {
  final said = await link.request(
    answer: identity.answer,
    deviceKey: identity.deviceKey,
    pass: identity.pass,
    method: 'org.status',
    body: '{}',
  );
  final Object? json;
  try {
    json = jsonDecode(said);
  } on FormatException {
    throw const LinkFailure(code: 'bad_answer');
  }
  if (json is! Map) throw const LinkFailure(code: 'not_admitted');
  switch (json['state']) {
    case 'admitted':
      break;
    case 'waiting' || 'refused':
      throw const LinkFailure(code: 'not_admitted');
    case final String state when state.isNotEmpty:
      throw const LinkFailure(code: updateNeeded);
    default:
      throw const LinkFailure(code: 'not_admitted');
  }
  if (json['sealed_places'] case final String text) {
    if (open(text, identity) case final places?) return places;
  }
  throw const LinkFailure(code: 'bad_answer');
}

/// The door's sealed places for [identity], or null when it has none for
/// this device (404 `unknown`). Throws [LinkFailure] when it can't be
/// reached or answers anything else.
Future<String?> _askDoor(
  OrgIdentity identity,
  SignReach sign,
  HttpClient? client,
) async {
  final rust.OrgReachRequest asked;
  try {
    asked = sign(identity.deviceKey, identity.answer.door);
  } catch (error) {
    throw LinkFailure(code: 'unsigned', message: '$error');
  }
  final http = client ?? HttpClient();
  http.connectionTimeout = const Duration(seconds: 15);
  try {
    final request = await http.postUrl(Uri.parse(asked.url))
      ..followRedirects = false
      ..headers.contentType = ContentType.json;
    for (final (name, value) in asked.headers) {
      request.headers.set(name, value);
    }
    request.write(asked.body);
    final response = await request.close().timeout(const Duration(seconds: 20));
    final bytes = await _upTo(
      response,
      mostReachAnswer,
    ).timeout(const Duration(seconds: 20));
    if (response.statusCode == HttpStatus.notFound) return null;
    if (response.statusCode != HttpStatus.ok || bytes == null) {
      throw LinkFailure(code: 'error', message: 'HTTP ${response.statusCode}');
    }
    final Object? json;
    try {
      json = jsonDecode(utf8.decode(bytes));
    } on FormatException {
      throw const LinkFailure(code: 'bad_answer');
    }
    if (json case {'places': final String text}) return text;
    throw const LinkFailure(code: 'bad_answer');
  } on SocketException catch (error) {
    throw LinkFailure(
      code: 'unreachable',
      message: '$error',
      unreachable: true,
    );
  } on TimeoutException catch (error) {
    throw LinkFailure(
      code: 'unreachable',
      message: '$error',
      unreachable: true,
    );
  } on HttpException catch (error) {
    throw LinkFailure(
      code: 'unreachable',
      message: '$error',
      unreachable: true,
    );
  } finally {
    if (client == null) http.close(force: true);
  }
}

/// [stream]'s bytes, or null once they pass [most].
Future<List<int>?> _upTo(Stream<List<int>> stream, int most) async {
  final bytes = BytesBuilder(copy: false);
  await for (final chunk in stream) {
    bytes.add(chunk);
    if (bytes.length > most) return null;
  }
  return bytes.takeBytes();
}

/// [rust.orgReachRequest], for [reachPlaces].
rust.OrgReachRequest signReach(String deviceKey, String door) =>
    rust.orgReachRequest(deviceKey: deviceKey, door: door);

/// [rust.orgOpenPlaces], as [OrgPlaces].
OrgPlaces? openPlaces(String sealed, OrgIdentity identity) {
  final opened = rust.orgOpenPlaces(
    sealed: sealed,
    org: identity.org,
    deviceKey: identity.deviceKey,
    pass: identity.pass,
  );
  if (opened == null) return null;
  return OrgPlaces(
    serial: opened.serial.toInt(),
    iat: opened.iat.toInt(),
    person: opened.person,
    places: [
      for (final place in opened.places)
        OrgPlace(
          endpoint: place.endpoint,
          name: place.name,
          role: switch (place.role) {
            'org' => OrgRole.org,
            'chat' => OrgRole.chat,
            _ => OrgRole.member,
          },
        ),
    ],
  );
}
