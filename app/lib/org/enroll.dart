// Joining an organization (interface 11 §2, §4): its link answered, the
// person signed in with Google, this device enrolled with the
// organization's Claktory under a key of its own, and the answer kept only
// once the organization's Claktory said so and its pass checked out. A
// waiting device asks again (org.status) with the same key, never a new
// Google sign-in.
import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data' show BytesBuilder;

import 'package:flutter/foundation.dart';

import 'google_sign_in.dart';
import 'join_link.dart' show isOrgLabel, orgLinkDomain;
import 'identities.dart';
import 'identity.dart';

/// The link client (app/rust's link.rs): a device key of this identity's
/// own, and signed requests to the organization's Claktory over
/// `claktory-link/1`.
abstract interface class OrgLink {
  /// A new device key, for one organization only.
  String newDeviceKey();

  /// [deviceKey]'s endpoint id, hex.
  String endpointHex(String deviceKey);

  /// One request ([method], its JSON [body]) to [answer]'s Claktory,
  /// signed by [deviceKey]; the answer's JSON body. Throws [LinkFailure].
  Future<String> request({
    required LinkAnswer answer,
    required String deviceKey,
    required String method,
    required String body,
    String? ticket,
    String? pass,
  });

  /// Whether [pass] is the organization's ([org]) for [deviceKey], in time.
  bool passHolds(String pass, String org, String deviceKey);
}

/// Why a link request didn't answer: refused with a code (03's list), or
/// the organization's Claktory couldn't be reached.
class LinkFailure implements Exception {
  const LinkFailure({
    required this.code,
    this.message = '',
    this.unreachable = false,
  });
  final String code;
  final String message;
  final bool unreachable;
  @override
  String toString() => 'LinkFailure($code: $message)';
}

/// What joining came to.
sealed class Joined {
  const Joined();
}

/// In: the identity is kept, with its pass.
class Admitted extends Joined {
  const Admitted(this.identity);
  final OrgIdentity identity;
}

/// Waiting for an admin to allow this device; the identity is kept with
/// its key, to ask again.
class Waiting extends Joined {
  const Waiting(this.identity);
  final OrgIdentity identity;
}

/// What an organization answers that this version doesn't know: a step
/// only a later version takes.
const updateNeeded = 'update_needed';

/// What an organization's Claktory answers `org.status` with once it lets
/// a device's key in no longer: removed or revoked there, or never let in.
/// Only then is signing in again, with a new key, the way back.
const orgSignInGone = {'revoked', 'removed', 'not_admitted'};

/// Refused, with the code the app acts on ([code], 03's list and the
/// door's, or `unreachable`), and the organization's words for a log.
class Refused extends Joined {
  const Refused(this.code, [this.message = '', this.email = '']);
  final String code;
  final String message;

  /// The account Google signed in, to name it in the refusal's words;
  /// empty when it's not known.
  final String email;
}

/// The email Google's [idToken] names, only to show which account signed
/// in ("Signed in as …", a refusal's words): whether it gets in is the
/// organization's Claktory's alone, from the token it checks itself.
String shownEmail(String idToken) {
  final parts = idToken.split('.');
  if (parts.length != 3) return '';
  try {
    final claims = jsonDecode(
      utf8.decode(base64Url.decode(base64Url.normalize(parts[1]))),
    );
    return claims is Map && claims['email'] is String
        ? claims['email'] as String
        : '';
  } on FormatException {
    return '';
  }
}

/// What a person typed, pasted or scanned as an organization's link
/// ("acme.claktory.com", with https:// or not); null for anything else,
/// such as a pairing code. Only https, except a test build's stand-in
/// organization on this machine ([linkAllowed]). Pasted words (an
/// invite: "Join Acme on Claktory: open https://acme.claktory.com/join
/// and sign in…") give their first link to an organization on
/// claktory.com, held to the same rules; any other address among words,
/// or a word that only has a dot in it, isn't taken for one.
Uri? orgLinkFrom(String text, {bool release = !kDebugMode}) {
  final trimmed = text.trim();
  if (trimmed.isEmpty) return null;
  if (!trimmed.contains(_space)) return _orgLink(trimmed, release: release);
  for (final word in trimmed.split(_space)) {
    final link = _orgLink(word.replaceAll(_wrapping, ''), release: release);
    if (link != null && _onClaktory(link.host)) return link;
  }
  return null;
}

final _space = RegExp(r'\s+');

/// Quotes, brackets and the sentence's own punctuation around a link.
final _wrapping = RegExp(
  r"""^[(<\["'\u201c\u2018]+|[)>\]"'\u201d\u2019.,;:!?]+$""",
);

/// An organization's own address on claktory.com: one label, neither
/// reserved nor too short ([isOrgLabel]).
bool _onClaktory(String host) {
  final name = host.toLowerCase();
  const domain = '.$orgLinkDomain';
  return name.endsWith(domain) &&
      isOrgLabel(name.substring(0, name.length - domain.length));
}

Uri? _orgLink(String trimmed, {required bool release}) {
  if (trimmed.isEmpty) return null;
  final hasScheme = trimmed.contains('://');
  final link = Uri.tryParse(hasScheme ? trimmed : 'https://$trimmed');
  if (link == null ||
      !linkAllowed(link, release: release) ||
      !(link.host.contains('.') || _loopback(link.host)) ||
      link.userInfo.isNotEmpty) {
    return null;
  }
  return link;
}

/// Whether the app may ask [link]: https; and only in a debug build
/// ([release] false; a profile build counts as a release, as on the
/// native side), plain http to this machine (127.0.0.1, ::1,
/// localhost), where a stand-in organization answers without TLS.
bool linkAllowed(Uri link, {bool release = !kDebugMode}) =>
    link.scheme == 'https' ||
    (!release && link.scheme == 'http' && _loopback(link.host));

bool _loopback(String host) =>
    const {'127.0.0.1', '::1', 'localhost'}.contains(host.toLowerCase());

/// Which of the organization's Google clients this platform signs in as
/// (11 §2).
String get googleClientKind => switch (defaultTargetPlatform) {
  TargetPlatform.iOS || TargetPlatform.macOS => 'apple',
  TargetPlatform.android => 'desktop',
  _ => 'desktop',
};

/// Asks [link] what organization it is (06 §B): over https only (or a
/// test build's stand-in, [linkAllowed]), following a redirect only on the
/// same host. Throws [LinkFailure]: `not_org` when it isn't an
/// organization's link, unreachable when there's no answer.
Future<LinkAnswer> lookUpOrg(
  Uri link, {
  HttpClient? client,
  bool release = !kDebugMode,
}) async {
  final http = client ?? HttpClient();
  http.connectionTimeout = const Duration(seconds: 15);
  try {
    var at = link;
    for (var hops = 0; hops < 4; hops++) {
      if (!linkAllowed(at, release: release) || at.host != link.host) break;
      final request = await http.getUrl(at)
        ..followRedirects = false
        ..headers.set(
          HttpHeaders.acceptHeader,
          'application/vnd.claktory.door+json',
        );
      final response = await request.close().timeout(
        const Duration(seconds: 20),
      );
      if (response.isRedirect) {
        final to = response.headers.value(HttpHeaders.locationHeader);
        await response.drain<void>();
        if (to == null) break;
        at = at.resolve(to);
        continue;
      }
      if (response.statusCode != HttpStatus.ok) {
        await response.drain<void>();
        break;
      }
      final bytes = await bytesUpTo(
        response,
        maxLinkAnswer,
      ).timeout(const Duration(seconds: 20));
      if (bytes == null) break;
      final Object? json;
      try {
        json = jsonDecode(utf8.decode(bytes));
      } on FormatException {
        break;
      }
      final answer = LinkAnswer.parse(link, json);
      if (answer == null || !answer.joinable) break;
      return answer;
    }
    throw const LinkFailure(code: 'not_org');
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
  } on HandshakeException catch (error) {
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

/// The most a link's answer may be, in bytes: anything longer isn't an
/// organization's.
const maxLinkAnswer = 64 * 1024;

/// [stream]'s bytes, or null once they pass [most] (it's left unread).
@visibleForTesting
Future<List<int>?> bytesUpTo(Stream<List<int>> stream, int most) async {
  final bytes = BytesBuilder(copy: false);
  await for (final chunk in stream) {
    if (bytes.length + chunk.length > most) return null;
    bytes.add(chunk);
  }
  return bytes.takeBytes();
}

/// Joins organizations for this device: [link] reaches their Claktories,
/// [identities] keeps what they let in.
class Enrollment {
  Enrollment({
    required this.link,
    required this.identities,
    required this.deviceName,
    required this.platform,
    Future<String> Function(
      GoogleClient client, {
      required String nonce,
      String? loginHint,
    })?
    signIn,
    Future<String?> Function(LinkAnswer answer, Map<String, Object?> body)?
    ticket,
  }) : _signIn = signIn ?? googleIdToken,
       _ticket = ticket ?? doorTicket;

  final OrgLink link;
  final OrgIdentities identities;

  /// "Ana's MacBook", as the organization lists this device.
  final String deviceName;

  /// "macos", "ios", "android", "windows", "linux".
  final String platform;
  final Future<String> Function(
    GoogleClient client, {
    required String nonce,
    String? loginHint,
  })
  _signIn;
  final Future<String?> Function(LinkAnswer answer, Map<String, Object?> body)
  _ticket;

  /// Signs in with Google and enrolls this device in [answer]'s
  /// organization under a new key of its own. Throws [SignInCancelled]
  /// when the person closed Google's sheet (nothing changed), and
  /// [SignInFailed] when the sheet couldn't do it. Once Google answers,
  /// it goes on only while [wanted] says so (the person may have
  /// cancelled meanwhile), else throws [SignInCancelled] with nothing
  /// sent.
  ///
  /// A key the organization let in is never given up for a new one while
  /// it still does: one kept here is asked where it stands first
  /// ([status]), and only once the organization says it's gone
  /// ([orgSignInGone]) is a new key made, with no Google sign-in before.
  Future<Joined> join(
    LinkAnswer answer, {
    String? loginHint,
    bool Function()? wanted,
  }) async {
    final kind = googleClientKind;
    final clientId = answer.google[kind] ?? '';
    if (clientId.isEmpty) return const Refused('no_google_client');
    var replacingGone = false;
    if (identities.of(answer.org) case final kept?
        when kept.state == OrgState.admitted) {
      final now = await status(kept);
      if (now is! Refused || !orgSignInGone.contains(now.code)) return now;
      replacingGone = true;
    }
    final key = link.newDeviceKey();
    final salt = newNonceSalt();
    final nonce = enrollNonce(
      org: answer.org,
      endpointHex: link.endpointHex(key),
      salt: salt,
    );
    final idToken = await _signIn(
      GoogleClient(
        clientId,
        // A desktop client's exchange needs its secret (11 §3).
        clientSecret: kind == 'desktop'
            ? answer.google['desktop_secret']
            : null,
      ),
      nonce: nonce,
      loginHint: loginHint,
    );
    if (wanted != null && !wanted()) throw const SignInCancelled();
    String? ticket;
    if (answer.door.isNotEmpty) {
      try {
        ticket = await _ticket(answer, {
          'id_token': idToken,
          'endpoint': link.endpointHex(key),
          'nonce_salt': salt,
        });
      } on LinkFailure catch (failure) {
        return Refused(failure.code, failure.message, shownEmail(idToken));
      }
    }
    final String said;
    try {
      said = await link.request(
        answer: answer,
        deviceKey: key,
        ticket: ticket,
        method: 'org.enroll',
        body: jsonEncode({
          'id_token': idToken,
          'nonce_salt': salt,
          'device_name': deviceName,
          'platform': platform,
        }),
      );
    } on LinkFailure catch (failure) {
      return Refused(failure.code, failure.message, shownEmail(idToken));
    }
    return _answered(
      said,
      OrgIdentity(answer: answer, deviceKey: key, email: shownEmail(idToken)),
      replacingGone: replacingGone,
    );
  }

  /// Asks again where [identity] stands (org.status): a waiting device
  /// learns it was allowed, an admitted one whether it still is.
  Future<Joined> status(OrgIdentity identity) async {
    final String said;
    try {
      said = await link.request(
        answer: identity.answer,
        deviceKey: identity.deviceKey,
        pass: identity.pass.isEmpty ? null : identity.pass,
        method: 'org.status',
        body: '{}',
      );
    } on LinkFailure catch (failure) {
      return Refused(failure.code, failure.message);
    }
    return _answered(said, identity);
  }

  /// [said], the organization's answer for [identity]: kept only when it
  /// admits or keeps it waiting, and an admission only with a pass that
  /// checks out.
  Future<Joined> _answered(
    String said,
    OrgIdentity identity, {
    bool replacingGone = false,
  }) async {
    final Object? json;
    try {
      json = jsonDecode(said);
    } on FormatException {
      return const Refused('bad_answer');
    }
    if (json is! Map) return const Refused('bad_answer');
    final email = json['email'] is String
        ? json['email'] as String
        : identity.email;
    switch (json['state']) {
      case 'admitted':
        final pass = json['pass'];
        if (pass is! String ||
            !link.passHolds(pass, identity.org, identity.deviceKey)) {
          return const Refused('bad_pass');
        }
        final person = passPerson(pass);
        // Where it may go is asked of the door once it's kept (06 §C),
        // never taken from this answer.
        final admitted = identity.copyWith(
          email: person.isEmpty ? email : person,
          pass: pass,
        );
        await identities.keep(admitted);
        return Admitted(admitted);
      case 'waiting':
        final waiting = identity.copyWith(email: email, pass: '');
        if (!await identities.keep(waiting, replacingGone: replacingGone)) {
          return Admitted(identities.of(identity.org)!);
        }
        return Waiting(waiting);
      case 'refused':
        final error = json['error'];
        return Refused(error is String && error.isNotEmpty ? error : 'error');
      // A step a later version knows (a second factor, say): kept waiting,
      // so the updated app carries on from here.
      case final String state when state.isNotEmpty:
        final waiting = identity.copyWith(email: email, pass: '');
        await identities.keep(waiting);
        return Refused(updateNeeded, '', email);
      default:
        return const Refused('bad_answer');
    }
  }
}

/// The door's ticket for an enrollment (06 §C): `POST <door>v1/ticket`,
/// over https only, as [linkAllowed] holds a link. Throws [LinkFailure]
/// with the door's `error` code, or unreachable.
Future<String?> doorTicket(
  LinkAnswer answer,
  Map<String, Object?> body, {
  HttpClient? client,
  bool release = !kDebugMode,
}) async {
  final door = Uri.tryParse(answer.door);
  // The link's rule: https, or a test build's stand-in on this computer.
  if (door == null || !linkAllowed(door, release: release)) {
    throw const LinkFailure(code: 'error', message: 'The door is not https.');
  }
  final http = client ?? HttpClient();
  try {
    final request = await http.postUrl(door.resolve('v1/ticket'))
      ..followRedirects = false
      ..headers.contentType = ContentType.json
      ..write(jsonEncode(body));
    final response = await request.close().timeout(const Duration(seconds: 20));
    final text = await response.transform(utf8.decoder).join();
    final Object? json;
    try {
      json = jsonDecode(text);
    } on FormatException {
      throw const LinkFailure(
        code: 'error',
        message: 'The door answered oddly.',
      );
    }
    if (json is Map && json['ticket'] is String) {
      return json['ticket'] as String;
    }
    throw LinkFailure(
      code: json is Map && json['error'] is String
          ? json['error'] as String
          : 'error',
      message: json is Map && json['message'] is String
          ? json['message'] as String
          : '',
    );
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
  } on HandshakeException catch (error) {
    throw LinkFailure(
      code: 'unreachable',
      message: '$error',
      unreachable: true,
    );
  } finally {
    if (client == null) http.close(force: true);
  }
}
