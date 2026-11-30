// Sign in with Google for joining an organization: the device asks Google
// for an ID token through the system's own sign-in (each platform behind
// the `factory/google` channel), and hands it to the organization's
// Claktory, which alone decides. Nothing from the sign-in is kept.
import 'dart:convert';
import 'dart:io' show Platform;
import 'dart:math';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

const _channel = MethodChannel('factory/google');

/// Google's own sign-in endpoints.
final googleAuthorize = Uri.parse(
  'https://accounts.google.com/o/oauth2/v2/auth',
);
final googleToken = Uri.parse('https://oauth2.googleapis.com/token');

/// Who asks Google: the organization's client id for this platform, and
/// where it signs in, Google's endpoints unless a test build points them
/// elsewhere ([testGoogleEndpoints]).
class GoogleClient {
  GoogleClient(this.clientId, {this.clientSecret, Uri? authorize, Uri? token})
    : authorize =
          authorize ?? testGoogleEndpoints?.authorize ?? googleAuthorize,
      token = token ?? testGoogleEndpoints?.token ?? googleToken;

  final String clientId;

  /// A desktop client's secret, which Google's code exchange asks for even
  /// with PKCE; null for the others, and for a stand-in issuer. Never
  /// logged or shown.
  final String? clientSecret;
  final Uri authorize;
  final Uri token;
}

/// Tests: the authorize and token endpoints of a stand-in issuer, in a
/// debug build only, as the native side allows. A release or profile build
/// always asks Google.
({Uri authorize, Uri token})? get testGoogleEndpoints => kDebugMode
    ? _testEndpoints ?? qaIssuerEndpoints(debugQaEnvironment())
    : null;

/// Where a debug build looks for a QA job's stand-in issuer: the app's
/// environment; tests give their own, so a shell's doesn't reach them.
@visibleForTesting
Map<String, String> Function() debugQaEnvironment = () => Platform.environment;
set testGoogleEndpoints(({Uri authorize, Uri token})? endpoints) =>
    _testEndpoints = endpoints;
({Uri authorize, Uri token})? _testEndpoints;

/// The stand-in issuer a QA job started for a debug build it runs, from
/// [environment]'s CLAKTORY_QA_ISSUER (the issuer's base URL, as
/// claktory-qa's ready line gives it; it serves from its root, so any path
/// there is dropped): a desktop app is started by the job, with no test to
/// set [testGoogleEndpoints].
({Uri authorize, Uri token})? qaIssuerEndpoints(
  Map<String, String> environment,
) {
  final issuer = Uri.tryParse(environment['CLAKTORY_QA_ISSUER'] ?? '');
  if (issuer == null || !issuer.hasScheme || issuer.host.isEmpty) return null;
  return (
    authorize: issuer.resolve('/authorize'),
    token: issuer.resolve('/token'),
  );
}

/// The person closed the sign-in, or said no on Google's page: nothing
/// changes.
class SignInCancelled implements Exception {
  const SignInCancelled();
}

/// The sign-in didn't work, with what to tell the person.
class SignInFailed implements Exception {
  const SignInFailed(this.message);
  final String message;
  @override
  String toString() => message;
}

/// Google's ID token for [client], carrying [nonce], after the person
/// chose their account; [loginHint] only fills in the chooser. Throws
/// [SignInCancelled] when they closed it, [SignInFailed] otherwise.
Future<String> googleIdToken(
  GoogleClient client, {
  required String nonce,
  String? loginHint,
}) async {
  try {
    final token = await _channel.invokeMethod<String>('idToken', {
      'clientId': client.clientId,
      'clientSecret': ?client.clientSecret,
      'authorize': client.authorize.toString(),
      'token': client.token.toString(),
      'nonce': nonce,
      'loginHint': ?loginHint,
    });
    if (token == null || token.isEmpty) {
      throw const SignInFailed("Google didn't send back a sign-in.");
    }
    return token;
  } on PlatformException catch (error) {
    throw switch (error.code) {
      'cancelled' => const SignInCancelled(),
      'busy' => const SignInFailed(
        'Another sign-in with Google is already open. Finish or close it '
        'first.',
      ),
      _ => SignInFailed(
        (error.message ?? '').isEmpty
            ? "Sign in with Google didn't work."
            : error.message!,
      ),
    };
  } on MissingPluginException {
    throw const SignInFailed(
      "Sign in with Google isn't available on this device yet.",
    );
  }
}

/// Closes Google's sheet if it's open, for Cancel beside it: its
/// [googleIdToken] then throws [SignInCancelled]. Where the platform can't
/// close it, it stays until the person does, and its answer is dropped.
Future<void> cancelGoogleSignIn() async {
  try {
    await _channel.invokeMethod<void>('cancel');
  } on PlatformException {
    return;
  } on MissingPluginException {
    return;
  }
}

/// A fresh salt for one attempt: 16 random bytes, base64url.
String newNonceSalt([Random? random]) {
  final source = random ?? Random.secure();
  return _b64(List<int>.generate(16, (_) => source.nextInt(256)));
}

/// The nonce an enrollment's sign-in carries, binding its token to the
/// organization ([org], its key as base64url), this device's endpoint
/// ([endpointHex]) and [salt], so a token taken from one device can't
/// enroll another.
String enrollNonce({
  required String org,
  required String endpointHex,
  required String salt,
}) => _b64(
  sha256
      .convert(
        utf8.encode('claktory enroll nonce v1\n$org\n$endpointHex\n$salt'),
      )
      .bytes,
);

String _b64(List<int> bytes) => base64Url.encode(bytes).replaceAll('=', '');
