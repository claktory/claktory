// Sign in with Google for joining an organization, the Dart side: the
// nonce binding a token to the organization, this device and one attempt
// (as factoryd's org/oidc.rs checks it), and what each platform's answer
// on `factory/google` becomes.
import 'package:factory_app/org/google_sign_in.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

const _channel = MethodChannel('factory/google');

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  // What a developer's shell has set never reaches what's checked here.
  setUp(() => debugQaEnvironment = () => const {});
  tearDown(() {
    messenger.setMockMethodCallHandler(_channel, null);
    testGoogleEndpoints = null;
  });

  test("a QA job's stand-in issuer, from the app's environment", () {
    final endpoints = qaIssuerEndpoints({
      'CLAKTORY_QA_ISSUER': 'http://127.0.0.1:51234',
    });
    expect(endpoints?.authorize, Uri.parse('http://127.0.0.1:51234/authorize'));
    expect(endpoints?.token, Uri.parse('http://127.0.0.1:51234/token'));
    expect(qaIssuerEndpoints({}), isNull);
    expect(qaIssuerEndpoints({'CLAKTORY_QA_ISSUER': 'not a url'}), isNull);
  });

  test('the nonce is sha256 over the organization, the endpoint and the '
      'salt, as base64url without padding', () {
    expect(
      enrollNonce(org: 'b3JnLWtleQ', endpointHex: 'ab' * 32, salt: 'c2FsdA'),
      'tX18p1WEQb0r7NFnjMGRGkTRDz1ok1CiW96QM_s1fm4',
    );
    // Each part changes it.
    final base = enrollNonce(org: 'o', endpointHex: 'e', salt: 's');
    expect(enrollNonce(org: 'p', endpointHex: 'e', salt: 's'), isNot(base));
    expect(enrollNonce(org: 'o', endpointHex: 'f', salt: 's'), isNot(base));
    expect(enrollNonce(org: 'o', endpointHex: 'e', salt: 't'), isNot(base));
  });

  test('a salt is 16 bytes, fresh each time', () {
    final salt = newNonceSalt();
    expect(salt, hasLength(22));
    expect(salt, isNot(contains('=')));
    expect(newNonceSalt(), isNot(salt));
  });

  test('asks the platform with the client, its endpoints and the nonce, '
      'and gives back the ID token', () async {
    MethodCall? asked;
    messenger.setMockMethodCallHandler(_channel, (call) async {
      asked = call;
      return 'id.token.here';
    });
    final token = await googleIdToken(
      GoogleClient('123.apps.googleusercontent.com'),
      nonce: 'n1',
    );
    expect(token, 'id.token.here');
    expect(asked!.method, 'idToken');
    expect(asked!.arguments, {
      'clientId': '123.apps.googleusercontent.com',
      'authorize': 'https://accounts.google.com/o/oauth2/v2/auth',
      'token': 'https://oauth2.googleapis.com/token',
      'nonce': 'n1',
    });

    await googleIdToken(
      GoogleClient('123.apps.googleusercontent.com'),
      nonce: 'n2',
      loginHint: 'ana@acme.com',
    );
    expect((asked!.arguments as Map)['loginHint'], 'ana@acme.com');
    expect((asked!.arguments as Map).containsKey('clientSecret'), isFalse);

    // A desktop client's secret goes with it, for the code exchange.
    await googleIdToken(
      GoogleClient('desk.apps.googleusercontent.com', clientSecret: 's3cret'),
      nonce: 'n3',
    );
    expect((asked!.arguments as Map)['clientSecret'], 's3cret');
  });

  test('a test build may point the endpoints at a stand-in issuer', () {
    testGoogleEndpoints = (
      authorize: Uri.parse('https://issuer.test/authorize'),
      token: Uri.parse('https://issuer.test/token'),
    );
    final client = GoogleClient('claktory-test');
    expect(client.authorize.toString(), 'https://issuer.test/authorize');
    expect(client.token.toString(), 'https://issuer.test/token');
  });

  test('closing the sheet is a cancel; anything else says what went '
      'wrong', () async {
    Future<Object?> answer(String code, [String? message]) {
      messenger.setMockMethodCallHandler(
        _channel,
        (_) async => throw PlatformException(code: code, message: message),
      );
      return googleIdToken(GoogleClient('c'), nonce: 'n');
    }

    await expectLater(answer('cancelled'), throwsA(isA<SignInCancelled>()));
    await expectLater(
      answer('busy'),
      throwsA(
        isA<SignInFailed>().having(
          (failure) => failure.message,
          'message',
          contains('already open'),
        ),
      ),
    );
    await expectLater(
      answer('failed', "Google couldn't be reached."),
      throwsA(
        isA<SignInFailed>().having(
          (failure) => failure.message,
          'message',
          "Google couldn't be reached.",
        ),
      ),
    );
    messenger.setMockMethodCallHandler(_channel, (_) async => null);
    await expectLater(
      googleIdToken(GoogleClient('c'), nonce: 'n'),
      throwsA(isA<SignInFailed>()),
    );
  });

  test("where the platform has no sign-in, it says so", () async {
    await expectLater(
      googleIdToken(GoogleClient('c'), nonce: 'n'),
      throwsA(
        isA<SignInFailed>().having(
          (failure) => failure.message,
          'message',
          contains("isn't available"),
        ),
      ),
    );
  });
}
