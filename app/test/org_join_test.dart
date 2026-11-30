// Joining an organization in Add a Claktory: the field takes its link, Join
// signs in with Google, and what the organization answers shows as the
// dialog's states; a cancelled sign-in changes nothing; a waiting device
// learns by itself when it's let in or refused.
import 'dart:async';
import 'dart:convert';

import 'package:factory_app/controls.dart' show showModal;
import 'package:factory_app/devices.dart' show FactoryChooser;
import 'package:factory_app/org/enroll.dart';
import 'package:factory_app/org/google_button.dart' show GoogleSignInButton;
import 'package:factory_app/org/google_sign_in.dart';
import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/org/join_view.dart';
import 'package:factory_app/org/join_words.dart' show breakingAtDots;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/sidebar.dart' show Sidebar;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _org = 'b3JnLWFjbWU';

class _Link implements OrgLink {
  var keys = 0;
  final asked = <({String method, String key})>[];
  Completer<String> answer = Completer();

  /// What making a key throws, when set: this device's side failing.
  Object? keyFails;

  @override
  String newDeviceKey() {
    if (keyFails case final error?) throw error;
    return 'key${++keys}';
  }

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
    asked.add((method: method, key: deviceKey));
    return this.answer.future;
  }

  @override
  bool passHolds(String pass, String org, String deviceKey) =>
      pass.split('.').last == deviceKey;
}

/// The organization's pass for [deviceKey], naming [person], as far as the
/// fake link checks one.
String _pass(String deviceKey, {String person = 'ana@acme.com'}) =>
    '${_b64(jsonEncode({'person': person}))}.$deviceKey';

String _b64(String text) =>
    base64Url.encode(utf8.encode(text)).replaceAll('=', '');

final _acme = LinkAnswer(
  link: Uri.parse('https://join.acme.com'),
  name: 'Acme',
  domain: 'acme.com',
  org: _org,
  enroll: 'ab' * 32,
  google: const {
    'apple': 'apple.apps.googleusercontent.com',
    'android_web': 'web.apps.googleusercontent.com',
    'desktop': 'desktop.apps.googleusercontent.com',
  },
);

/// Google's ID token naming [email], as far as the app reads one.
String _token(String email) => 'h.${_b64(jsonEncode({'email': email}))}.s';

void main() {
  late Harness harness;
  late OrgIdentities orgs;
  late _Link link;
  late List<String?> hints;
  late Completer<String> google;
  late List<LinkFailure?> backs;
  late int closes;

  /// How often Join said the organization opened ([OrgJoin.opened]).
  late int told;
  late List<OrgIdentity> opened;
  late StreamSubscription<OrgIdentity> listening;

  Future<Enrollment> enrollment(OrgIdentities identities) async => Enrollment(
    link: link,
    identities: identities,
    deviceName: "Ana's MacBook",
    platform: 'macos',
    signIn: (client, {required nonce, loginHint}) {
      hints.add(loginHint);
      return google.future;
    },
  );

  // Inside each test's own zone, so its futures complete as it pumps.
  void start() {
    harness = Harness(Workspace());
    orgs = harness.connections.orgs;
    link = _Link();
    hints = [];
    google = Completer();
    backs = [];
    closes = 0;
    told = 0;
    opened = [];
    listening = orgs.opened.listen(opened.add);
    addTearDown(listening.cancel);
  }

  Future<void> show(
    WidgetTester tester, {
    Uri? from,
    LinkAnswer? answer,
    String? loginHint,
    Future<LinkAnswer> Function(Uri link)? lookUp,
    bool offersBack = true,
  }) async {
    await harness.show(
      tester,
      home: Center(
        child: SizedBox(
          width: 460,
          child: OrgJoin(
            link: from,
            answer: answer,
            loginHint: loginHint,
            close: () => closes++,
            opened: () => told++,
            back: backs.add,
            offersBack: offersBack,
            lookUp: lookUp ?? (_) async => _acme,
            enrollment: enrollment,
          ),
        ),
      ),
    );
    await pumpFrames(tester);
  }

  testWidgets(
    'the link looked up, Join, Google, then admitted: kept, opened and '
    'closed',
    (tester) async {
      start();
      final looked = Completer<LinkAnswer>();
      await show(
        tester,
        from: Uri.parse('https://join.acme.com'),
        lookUp: (_) => looked.future,
      );
      expect(
        find.text(breakingAtDots('Looking up join.acme.com…')),
        findsOneWidget,
      );
      looked.complete(_acme);
      await pumpFrames(tester);
      expect(find.text('Join Acme'), findsOneWidget);
      expect(find.text(breakingAtDots('acme.com')), findsOneWidget);
      expect(
        find.text(
          'Sign in with your ${breakingAtDots('acme.com')} Google account.',
        ),
        findsOneWidget,
      );

      await tester.tap(find.text('Sign in with Google'));
      await pumpFrames(tester);
      expect(find.text('Finish signing in with Google'), findsOneWidget);
      expect(link.asked, isEmpty);

      // The token's own claim, which the organization's pass overrides.
      google.complete(_token('ana.old@acme.com'));
      await pumpFrames(tester);
      expect(find.text('Joining Acme…'), findsOneWidget);
      expect(link.asked.single.method, 'org.enroll');

      link.answer.complete(
        jsonEncode({
          'state': 'admitted',
          'pass': _pass('key1'),
          'places': ['cd'],
          'names': {'cd': 'Sales'},
        }),
      );
      await pumpFrames(tester);
      final kept = orgs.of(_org)!;
      expect(kept.state, OrgState.admitted);
      expect(kept.email, 'ana@acme.com');
      expect(opened.single.org, _org);
      expect(closes, 1);
      expect(told, 1);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets("a failure on this device's side says so, rather than waiting on "
      'Google forever', (tester) async {
    start();
    link.keyFails = StateError('flutter_rust_bridge has not been initialized');
    await show(tester, answer: _acme);
    await tester.tap(find.text('Sign in with Google'));
    await pumpFrames(tester);
    google.complete(_token('ana@acme.com'));
    await pumpFrames(tester);
    expect(find.text("Couldn't join Acme"), findsOneWidget);
    expect(
      find.text('Something went wrong on this Mac. Try again.'),
      findsOneWidget,
    );
    expect(find.text('Finish signing in with Google'), findsNothing);
    expect(link.asked, isEmpty);
    expect(orgs.of(_org), isNull);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets(
    "Join's words read as text and Sign in with Google as a button of its "
    'own, in a dialog as on a desktop',
    (tester) async {
      start();
      final semantics = tester.ensureSemantics();
      await harness.show(tester, home: const SizedBox());
      showModal(
        tester.element(find.byType(SizedBox).first),
        (context, close) => OrgJoin(
          answer: _acme,
          close: close,
          back: backs.add,
          lookUp: (_) async => _acme,
          enrollment: enrollment,
        ),
      );
      await pumpFrames(tester);
      final button = tester.getSemantics(find.byType(GoogleSignInButton));
      expect(button.label, 'Sign in with Google');
      expect(button.getSemanticsData().flagsCollection.isButton, isTrue);
      for (final words in [
        'Join Acme',
        breakingAtDots('acme.com'),
        'Sign in with your ${breakingAtDots('acme.com')} Google account.',
      ]) {
        final node = tester.getSemantics(find.text(words));
        expect(node, isNot(same(button)), reason: words);
        expect(node.label, isNot(contains('Sign in with Google')));
        expect(
          node.getSemanticsData().flagsCollection.isButton,
          isFalse,
          reason: words,
        );
      }
      semantics.dispose();
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );

  testWidgets(
    "Cancel while Google's sheet is open goes back to Join, and its late "
    'answer enrolls nothing',
    (tester) async {
      start();
      await show(tester, answer: _acme);
      await tester.tap(find.text('Sign in with Google'));
      await pumpFrames(tester);
      await tester.tap(find.text('Cancel'));
      await pumpFrames(tester);
      expect(find.text('Join Acme'), findsOneWidget);

      google.complete(_token('ana@acme.com'));
      await pumpFrames(tester);
      expect(link.asked, isEmpty);
      expect(orgs.all, isEmpty);
      expect(find.text('Join Acme'), findsOneWidget);
      expect(closes, 0);
      expect(told, 0);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets("Join names the organization's domain, bold, where its link "
      'vouches for it', (tester) async {
    start();
    await show(tester, answer: _acme);
    final vouched = tester.widget<Text>(
      find.text(
        'Sign in with your ${breakingAtDots('acme.com')} Google account.',
      ),
    );
    final bold = [
      for (final span in (vouched.textSpan! as TextSpan).children!)
        if ((span as TextSpan).style?.fontWeight == FontWeight.w600) span.text,
    ];
    expect(bold, [breakingAtDots('acme.com')]);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('a link pasted in the field: Join has ‹ Back to it', (
    tester,
  ) async {
    start();
    await show(tester, from: Uri.parse('https://join.acme.com'));
    expect(find.text('‹ Back'), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('opened by the link itself, Join has no Back', (tester) async {
    start();
    await show(
      tester,
      from: Uri.parse('https://join.acme.com/join'),
      offersBack: false,
    );
    expect(find.text('Join Acme'), findsOneWidget);
    expect(find.text('‹ Back'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('a domain its link doesn\'t vouch for goes unnamed: any '
      'Google account', (tester) async {
    start();
    final lookAlike = LinkAnswer(
      link: Uri.parse('https://acme.claktory.com'),
      name: 'Acme',
      domain: 'acme.com',
      org: _org,
      enroll: 'ab' * 32,
      google: _acme.google,
    );
    await show(tester, answer: lookAlike);
    expect(find.text('Sign in with your Google account.'), findsOneWidget);
    expect(find.textContaining('acme.com Google'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("closing Google's sheet comes back to Join with nothing said", (
    tester,
  ) async {
    start();
    await show(tester, answer: _acme);
    await tester.tap(find.text('Sign in with Google'));
    await pumpFrames(tester);
    google.completeError(const SignInCancelled());
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsOneWidget);
    expect(
      find.text(
        'Sign in with your ${breakingAtDots('acme.com')} Google account.',
      ),
      findsOne,
    );
    expect(orgs.all, isEmpty);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets(
    'an email Acme refuses names the account, and Use another account '
    'opens the chooser without filling it',
    (tester) async {
      start();
      await show(tester, answer: _acme, loginHint: 'ana@acme.com');
      await tester.tap(find.text('Sign in with Google'));
      await pumpFrames(tester);
      expect(hints, ['ana@acme.com']);
      google.complete(_token('ana@gmail.com'));
      await pumpFrames(tester);
      link.answer.completeError(const LinkFailure(code: 'not_admitted'));
      await pumpFrames(tester);
      expect(find.text("ana@gmail.com can't join Acme"), findsOneWidget);
      expect(orgs.all, isEmpty);

      google = Completer();
      await tester.tap(find.text('Use another account'));
      await pumpFrames(tester);
      expect(hints, ['ana@acme.com', null]);
      expect(find.text('Finish signing in with Google'), findsOneWidget);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets('a refusal Try again goes back to Join', (tester) async {
    start();
    await show(tester, answer: _acme);
    await tester.tap(find.text('Sign in with Google'));
    await pumpFrames(tester);
    google.complete(_token('ana@acme.com'));
    await pumpFrames(tester);
    link.answer.completeError(const LinkFailure(code: 'stale_proof'));
    await pumpFrames(tester);
    expect(find.text("Couldn't confirm your Google sign-in"), findsOneWidget);
    await tester.tap(find.text('Try again'));
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsOneWidget);
  });

  testWidgets("a door that can't check the sign-in just now says to try "
      'again in a moment, with Try again', (tester) async {
    start();
    await show(tester, answer: _acme);
    await tester.tap(find.text('Sign in with Google'));
    await pumpFrames(tester);
    google.complete(_token('ana@acme.com'));
    await pumpFrames(tester);
    link.answer.completeError(const LinkFailure(code: 'unavailable'));
    await pumpFrames(tester);
    expect(find.text("Acme can't let anyone in right now"), findsOneWidget);
    expect(find.text('Try again in a moment.'), findsOneWidget);
    expect(find.text('Try again'), findsOneWidget);
    expect(orgs.all, isEmpty);
  });

  testWidgets('waiting: kept with its key, opened, and the dialog closes', (
    tester,
  ) async {
    start();
    await show(tester, answer: _acme);
    await tester.tap(find.text('Sign in with Google'));
    await pumpFrames(tester);
    google.complete(_token('ana@acme.com'));
    await pumpFrames(tester);
    link.answer.complete('{"state":"waiting"}');
    await pumpFrames(tester);
    expect(orgs.of(_org)!.state, OrgState.waiting);
    expect(orgs.of(_org)!.deviceKey, 'key1');
    expect(opened.single.state, OrgState.waiting);
    expect(closes, 1);
    expect(told, 1);
  });

  testWidgets('a link that answers nothing goes back to the field, saying '
      'why', (tester) async {
    start();
    await show(
      tester,
      from: Uri.parse('https://join.acme.com'),
      lookUp: (_) async =>
          throw const LinkFailure(code: 'unreachable', unreachable: true),
    );
    expect(backs.single?.unreachable, isTrue);
  });

  testWidgets('a link to an organization joined here already opens it and '
      'closes', (tester) async {
    start();
    await orgs.keep(
      OrgIdentity(
        answer: _acme,
        email: 'ana@acme.com',
        deviceKey: 'key0',
        pass: _pass('key0'),
      ),
    );
    await show(tester, from: Uri.parse('https://join.acme.com'));
    expect(opened.single.deviceKey, 'key0');
    expect(closes, 1);
    expect(told, 1);
    expect(link.asked, isEmpty);
  });

  testWidgets("Join names where the link really is: a domain the link's "
      'host is under, else the host, never a domain it only claims', (
    tester,
  ) async {
    start();
    final impostor = LinkAnswer(
      link: Uri.parse('https://acme-join.example'),
      name: 'Acme',
      domain: 'acme.com',
      org: _org,
      enroll: 'ab' * 32,
      google: _acme.google,
    );
    await show(tester, answer: impostor);
    expect(find.text('Join Acme'), findsOneWidget);
    expect(find.text(breakingAtDots('acme-join.example')), findsOneWidget);
    expect(find.text(breakingAtDots('acme.com')), findsNothing);
  });

  testWidgets(
    'Cancel while Acme answers keeps what it enrolled, without opening it',
    (tester) async {
      start();
      await show(tester, answer: _acme);
      await tester.tap(find.text('Sign in with Google'));
      await pumpFrames(tester);
      google.complete(_token('ana@acme.com'));
      await pumpFrames(tester);
      expect(find.text('Joining Acme…'), findsOneWidget);
      await tester.tap(find.text('Cancel'));
      await pumpFrames(tester);
      expect(find.text('Join Acme'), findsOneWidget);

      link.answer.complete('{"state":"waiting"}');
      await pumpFrames(tester);
      expect(orgs.of(_org)!.state, OrgState.waiting);
      expect(opened, isEmpty);
      expect(closes, 0);
      expect(told, 0);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  test("a link's answer past 64 KiB isn't read", () async {
    Stream<List<int>> chunks(int count) => Stream.fromIterable([
      for (var i = 0; i < count; i++) List.filled(1024, 32),
    ]);
    expect(await bytesUpTo(chunks(64), maxLinkAnswer), hasLength(64 * 1024));
    expect(await bytesUpTo(chunks(65), maxLinkAnswer), isNull);
  });

  test('a host or an email breaks only before its dots and after its @, '
      "never at a sentence's full stop", () {
    expect(
      breakingAtDots('Signed in as ana@acme.claktory.com. Done.'),
      'Signed in as ana@\u200Bacme\u200B.claktory\u200B.com. Done.',
    );
  });

  group('the waiting page', () {
    final waiting = OrgIdentity(
      answer: _acme,
      email: 'ana@acme.com',
      deviceKey: 'key1',
    );

    Future<void> showWaiting(WidgetTester tester) async {
      await orgs.keep(waiting);
      await harness.show(
        tester,
        home: OrgWaitingPage(
          identity: waiting,
          enrollment: enrollment,
          every: const Duration(seconds: 30),
        ),
      );
      await pumpFrames(tester);
    }

    testWidgets('asks again every 30 seconds, and opens Acme once allowed', (
      tester,
    ) async {
      start();
      await showWaiting(tester);
      expect(find.text('Waiting for Acme to allow this Mac'), findsOneWidget);
      expect(
        find.text(breakingAtDots('Signed in as ana@acme.com')),
        findsOneWidget,
      );
      expect(link.asked.single, (method: 'org.status', key: 'key1'));
      link.answer.complete('{"state":"waiting"}');
      await pumpFrames(tester);
      expect(opened, isEmpty);

      link.answer = Completer();
      await tester.pump(const Duration(seconds: 30));
      expect(link.asked, hasLength(2));
      link.answer.complete(
        jsonEncode({'state': 'admitted', 'pass': _pass('key1')}),
      );
      await pumpFrames(tester);
      expect(orgs.of(_org)!.state, OrgState.admitted);
      expect(opened.single.state, OrgState.admitted);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets('refused by an admin: says so, stops asking, and Remove '
        'takes Acme off this Mac', (tester) async {
      start();
      await showWaiting(tester);
      link.answer.completeError(const LinkFailure(code: 'not_admitted'));
      await pumpFrames(tester);
      expect(find.text("Acme didn't allow this Mac"), findsOneWidget);
      await tester.pump(const Duration(seconds: 60));
      expect(link.asked, hasLength(1));
      await tester.tap(find.text('Remove from this Mac'));
      await pumpFrames(tester);
      expect(orgs.all, isEmpty);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets('a step this version doesn\'t know: says to update this '
        'app, stops asking, and keeps Acme', (tester) async {
      start();
      await showWaiting(tester);
      link.answer.complete('{"state":"second_factor"}');
      await pumpFrames(tester);
      expect(
        find.text('Update this app to finish joining Acme'),
        findsOneWidget,
      );
      expect(
        find.text(
          "This version doesn't know a step Acme asks for. Update it, then "
          'join again.',
        ),
        findsOneWidget,
      );
      await tester.pump(const Duration(seconds: 60));
      expect(link.asked, hasLength(1));
      expect(orgs.of(_org)!.state, OrgState.waiting);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets("a Claktory that doesn't answer keeps it waiting", (
      tester,
    ) async {
      start();
      await showWaiting(tester);
      link.answer.completeError(
        const LinkFailure(code: 'unreachable', unreachable: true),
      );
      await pumpFrames(tester);
      expect(find.text('Waiting for Acme to allow this Mac'), findsOneWidget);
      link.answer = Completer();
      await tester.pump(const Duration(seconds: 30));
      expect(link.asked, hasLength(2));
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
  });

  group('Add a Claktory with a code', () {
    Future<void> chooser(WidgetTester tester) async {
      await harness.show(tester);
      await pumpFrames(tester);
      unawaited(
        showModal(
          tester.element(find.byType(Sidebar).first),
          (context, close) => FactoryChooser(close: close, code: true),
        ),
      );
      await pumpFrames(tester);
    }

    testWidgets('takes a code or a link, and says when it is neither', (
      tester,
    ) async {
      start();
      await chooser(tester);
      expect(find.text('Code or link'), findsOneWidget);
      await tester.enterText(find.byType(EditableText).last, 'nonsense');
      await tester.pump();
      expect(
        find.text("That's not a Claktory code or an organization's link."),
        findsOneWidget,
      );
      await tester.enterText(
        find.byType(EditableText).last,
        'acme.claktory.com',
      );
      await tester.pump();
      expect(
        find.text("That's not a Claktory code or an organization's link."),
        findsNothing,
      );
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets(
      "a link that isn't an organization's comes back to the field, kept",
      (tester) async {
        start();
        await chooser(tester);
        await tester.enterText(find.byType(EditableText).last, 'example.com');
        await tester.pump();
        await tester.tap(find.text('Connect'));
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 200)),
        );
        await pumpFrames(tester);
        expect(
          find.text("That's not a Claktory code or an organization's link."),
          findsOneWidget,
        );
        expect(find.text('Add a Claktory with a code'), findsOneWidget);
      },
      variant: TargetPlatformVariant.only(TargetPlatform.macOS),
    );
  });
}
