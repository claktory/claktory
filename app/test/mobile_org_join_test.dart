// Joining an organization on a phone: its link pasted where a code goes
// opens Join as a screen of its own, Sign in with Google at its foot; what
// the organization answers then shows in place, and Back always returns to
// the field with the link still in it. With SHOTS set, PNGs of Join and
// the waiting page on an iPhone SE and a Pro Max, at the default text size
// and the largest (AX5):
//   SHOTS=/tmp/org-join flutter test test/mobile_org_join_test.dart
// and of the first screen and Join an organization's form.
// test-bundle: alone (loads the app's fonts)
import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/android/window_back_host.dart';
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/mobile/platform_policy.dart';
import 'package:factory_app/org/enroll.dart';
import 'package:factory_app/org/google_button.dart';
import 'package:factory_app/org/google_sign_in.dart';
import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scanner.dart';
import 'package:factory_app/identity.dart' show Palette;
import 'package:factory_app/ipad/pair_step.dart' show pairScreenKey;
import 'package:factory_app/org/join_words.dart' show breakingAtDots;
import 'package:factory_app/phone.dart' show PairScreen;
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart' show OffsetLayer, RenderParagraph;
import 'package:flutter/services.dart' show SystemChannels;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'pair_start.dart' show pastPairStart;
import 'phone_sizes_test.dart' show loadGeist;

const _org = 'b3JnLWFjbWU';

class _Link implements OrgLink {
  var keys = 0;
  final asked = <({String method, String key})>[];
  Completer<String> answer = Completer();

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
  }) {
    asked.add((method: method, key: deviceKey));
    return this.answer.future;
  }

  @override
  bool passHolds(String pass, String org, String deviceKey) =>
      pass == 'pass-for-$deviceKey';
}

final _acme = LinkAnswer(
  link: Uri.parse('https://acme.claktory.com'),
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
String _token(String email) =>
    'h.${base64Url.encode(utf8.encode(jsonEncode({'email': email}))).replaceAll('=', '')}.s';

const _pro = Size(393, 852);
const _se = Size(375, 667);
const _proMax = Size(440, 956);

/// iOS's largest text size, AX5: its body's 53 points over 17.
const _ax5 = 3.12;

Future<void> _shot(WidgetTester tester, String name) async {
  final folder = Platform.environment['SHOTS'];
  if (folder == null) return;
  final boundary = tester.binding.renderViews.first;
  final layer = boundary.debugLayer! as OffsetLayer;
  final image = await tester.runAsync(
    () => layer.toImage(Offset.zero & boundary.size, pixelRatio: 2),
  );
  final bytes = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.png),
  );
  Directory(folder).createSync(recursive: true);
  File('$folder/$name.png').writeAsBytesSync(bytes!.buffer.asUint8List());
}

/// [shown]'s lines, wherever it's on screen, start only after a space, before
/// a dot or after an @: never inside a word.
void expectBreaksOnlyAtDots(WidgetTester tester, String shown) {
  final text = breakingAtDots(shown);
  for (final paragraph in tester.renderObjectList<RenderParagraph>(
    find.text(text),
  )) {
    final painter = TextPainter(
      text: paragraph.text,
      textDirection: paragraph.textDirection,
      textAlign: paragraph.textAlign,
      textScaler: paragraph.textScaler,
    )..layout(maxWidth: paragraph.size.width);
    addTearDown(painter.dispose);
    for (var offset = 1; offset < text.length; offset++) {
      final line = painter.getLineBoundary(TextPosition(offset: offset));
      if (line.start != offset) continue;
      expect(
        [' ', '\u200B'],
        contains(text[offset - 1]),
        reason: '$shown breaks before "${text.substring(offset)}"',
      );
    }
  }
}

void main() {
  setUpAll(loadGeist);

  late Harness harness;
  late OrgIdentities orgs;
  late _Link link;
  late List<String?> hints;
  late Completer<String> google;
  late Completer<LinkAnswer> looked;
  late int lookups;
  late List<Uri> lookedUp;
  late List<OrgIdentity> opened;

  Future<void> start(
    WidgetTester tester, {
    Size size = _pro,
    double textScale = 1,
    bool android = false,
    CameraAccess camera = CameraAccess.unavailable,
    bool pastStart = true,
  }) async {
    debugDefaultTargetPlatformOverride = android
        ? TargetPlatform.android
        : TargetPlatform.iOS;
    if (android) {
      PhonePlatformPolicy.debugAndroidPolicy = true;
      addTearDown(() => PhonePlatformPolicy.debugAndroidPolicy = false);
    }
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    harness = Harness(Workspace(), localBackend: false);
    harness.camera.state = camera;
    orgs = harness.connections.orgs;
    link = _Link();
    hints = [];
    google = Completer();
    looked = Completer();
    lookups = 0;
    lookedUp = [];
    opened = [];
    final listening = orgs.opened.listen(opened.add);
    addTearDown(listening.cancel);
    tester.view.padding = size == _se
        ? const FakeViewPadding(top: 20)
        : const FakeViewPadding(top: 62, bottom: 34);
    addTearDown(tester.view.resetPadding);
    tester.platformDispatcher.textScaleFactorTestValue = textScale;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await harness.show(
      tester,
      size: size,
      home: Builder(
        builder: (context) {
          // As the phone shows it with no Claktory: the whole screen, inside
          // its safe areas.
          final screen = ColoredBox(
            color: Palette.of(context).canvas,
            child: SafeArea(
              child: PairScreen(
                // The window's own key, which a tapped link reaches.
                key: pairScreenKey,
                orgLookUp: (asked) {
                  lookups++;
                  lookedUp.add(asked);
                  return looked.future;
                },
                orgEnrollment: (identities) async => Enrollment(
                  link: link,
                  identities: identities,
                  deviceName: "Ana's iPhone",
                  platform: 'ios',
                  signIn: (client, {required nonce, loginHint}) {
                    hints.add(loginHint);
                    return google.future;
                  },
                ),
              ),
            ),
          );
          return android
              ? AndroidWindowBackHost(window: 'phone', child: screen)
              : screen;
        },
      ),
    );
    await pumpFrames(tester);
    if (pastStart) {
      await pastPairStart(tester, paste: camera == CameraAccess.unavailable);
    }
  }

  Future<void> paste(WidgetTester tester, String text) async {
    await tester.enterText(find.byType(EditableText).last, text);
    await tester.pump();
  }

  Future<void> tap(WidgetTester tester, String label) async {
    final target = find.text(label);
    await tester.ensureVisible(target);
    await pumpFrames(tester);
    await tester.tap(target);
    await pumpFrames(tester);
  }

  Future<void> toJoin(WidgetTester tester) async {
    await paste(tester, 'acme.claktory.com');
    await tap(tester, 'Connect');
    looked.complete(_acme);
    await pumpFrames(tester);
  }

  testWidgets('a pasted link: Looking up, then Join with Sign in with '
      'Google at the foot, then waiting for Acme', (tester) async {
    await start(tester);
    await paste(tester, 'acme.claktory.com');
    await tap(tester, 'Connect');
    expect(
      find.text(breakingAtDots('Looking up acme.claktory.com…')),
      findsOneWidget,
    );
    // Looked up in place: the field stays, with Connect dimmed under it.
    expect(
      tester.widget<EditableText>(find.byType(EditableText)).controller.text,
      'acme.claktory.com',
    );
    final connect = find.ancestor(
      of: find.text('Connect'),
      matching: find.byType(Button),
    );
    expect(tester.widget<Button>(connect).onPressed, isNull);

    looked.complete(_acme);
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsOneWidget);
    expect(find.text(breakingAtDots('acme.claktory.com')), findsOneWidget);
    expect(find.text('Sign in with your Google account.'), findsOne);
    // Under the thumb: the button's foot within a thumb's reach of the
    // screen's.
    final button = tester.getRect(find.byType(GoogleSignInButton));
    expect(button.bottom, greaterThan(_pro.height - 120));
    expect(button.height, greaterThanOrEqualTo(44));

    await tester.tap(find.byType(GoogleSignInButton));
    await pumpFrames(tester);
    expect(link.asked, isEmpty);
    google.complete(_token('ana@acme.com'));
    await pumpFrames(tester);
    expect(find.text('Joining Acme…'), findsOneWidget);
    expect(link.asked.single.method, 'org.enroll');

    link.answer.complete('{"state":"waiting"}');
    await pumpFrames(tester);
    expect(orgs.of(_org)!.state, OrgState.waiting);
    expect(opened.single.state, OrgState.waiting);
    expect(find.text('Waiting for Acme to allow this iPhone'), findsOne);
    // Nothing to close on a phone: it's left.
    expect(
      find.textContaining('so you can leave Claktory meanwhile'),
      findsOne,
    );
    expect(
      find.text(breakingAtDots('Signed in as ana@acme.com')),
      findsOneWidget,
    );

    // Acme is this phone's only place now: its page is where the app
    // starts, with Menu and no Back.
    expect(find.bySemanticsLabel('Back'), findsNothing);
    expect(find.bySemanticsLabel('Menu'), findsOneWidget);
  });

  testWidgets('let in: kept and opened', (tester) async {
    await start(tester);
    await toJoin(tester);
    await tester.tap(find.byType(GoogleSignInButton));
    await pumpFrames(tester);
    google.complete(_token('ana@acme.com'));
    await pumpFrames(tester);
    link.answer.complete(
      jsonEncode({
        'state': 'admitted',
        'pass': 'pass-for-key1',
        'places': ['cd'],
        'names': {'cd': 'Sales'},
      }),
    );
    await pumpFrames(tester);
    expect(orgs.of(_org)!.state, OrgState.admitted);
    expect(opened.single.org, _org);
    expect(find.text('Join Acme'), findsNothing);
  });

  testWidgets("closing Google's sheet comes back to Join, nothing said", (
    tester,
  ) async {
    await start(tester);
    await toJoin(tester);
    await tester.tap(find.byType(GoogleSignInButton));
    await pumpFrames(tester);
    google.completeError(const SignInCancelled());
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsOneWidget);
    expect(orgs.all, isEmpty);
    expect(link.asked, isEmpty);
  });

  testWidgets('an account Acme refuses is named, and Use another account '
      'signs in again without it', (tester) async {
    await start(tester);
    await toJoin(tester);
    await tester.tap(find.byType(GoogleSignInButton));
    await pumpFrames(tester);
    google.complete(_token('ana@gmail.com'));
    await pumpFrames(tester);
    link.answer.completeError(const LinkFailure(code: 'not_admitted'));
    await pumpFrames(tester);
    expect(
      find.text(breakingAtDots("ana@gmail.com can't join Acme")),
      findsOneWidget,
    );
    expect(find.text(breakingAtDots('acme.claktory.com')), findsOneWidget);
    expect(orgs.all, isEmpty);

    google = Completer();
    await tap(tester, 'Use another account');
    expect(hints, [null, null]);
    google.completeError(const SignInCancelled());
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsOneWidget);
  });

  testWidgets('Back while Google is asked leaves Join, and its late answer '
      'enrolls nothing', (tester) async {
    await start(tester);
    await toJoin(tester);
    await tester.tap(find.byType(GoogleSignInButton));
    await pumpFrames(tester);
    await tester.tap(find.bySemanticsLabel('Back'));
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsNothing);
    google.complete(_token('ana@acme.com'));
    await pumpFrames(tester);
    expect(link.asked, isEmpty);
    expect(orgs.all, isEmpty);
  });

  testWidgets("Android's Back on Join returns to the field with the link "
      "in it; on the waiting page, Acme's the only place, it's Android's "
      'own, leaving the app', (tester) async {
    await start(tester, android: true);
    await toJoin(tester);
    expect(find.text('Join Acme'), findsOneWidget);
    expect(await tester.binding.handlePopRoute(), isTrue);
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsNothing);
    expect(find.text('acme.claktory.com'), findsOneWidget);

    looked = Completer()..complete(_acme);
    link.answer.complete('{"state":"waiting"}');
    google.complete(_token('ana@acme.com'));
    await tap(tester, 'Connect');
    await tester.tap(find.byType(GoogleSignInButton));
    await pumpFrames(tester);
    expect(find.textContaining('Waiting for Acme'), findsOneWidget);
    expect(await tester.binding.handlePopRoute(), isFalse);
    await pumpFrames(tester);
    expect(find.textContaining('Waiting for Acme'), findsOneWidget);
  });

  testWidgets("a link that isn't reached comes back to the field saying "
      'so, with Try again', (tester) async {
    await start(tester);
    await paste(tester, 'acme.claktory.com');
    await tap(tester, 'Connect');
    looked.completeError(
      const LinkFailure(code: 'unreachable', unreachable: true),
    );
    await pumpFrames(tester);
    expect(
      find.text(
        "Can't reach acme.claktory.com. Check your connection and try again.",
      ),
      findsOneWidget,
    );
    looked = Completer();
    await tap(tester, 'Try again');
    expect(
      find.text(breakingAtDots('Looking up acme.claktory.com…')),
      findsOneWidget,
    );
  });

  testWidgets("a scanned link that isn't an organization's says so over "
      'the camera, and isn\'t looked up again while in view', (tester) async {
    await start(tester, camera: CameraAccess.granted);
    harness.camera.scan('https://example.com');
    await pumpFrames(tester);
    expect(
      find.text(breakingAtDots('Looking up example.com…')),
      findsOneWidget,
    );
    looked.completeError(const LinkFailure(code: 'not_org'));
    await pumpFrames(tester);
    expect(
      find.text("That's not a Claktory code or an organization's link."),
      findsOneWidget,
    );
    harness.camera.scan('https://example.com');
    await pumpFrames(tester);
    expect(find.textContaining('Looking up'), findsNothing);
    expect(lookups, 1);
  });

  testWidgets("a link that isn't an organization's can't be joined", (
    tester,
  ) async {
    await start(tester);
    await paste(tester, 'example.com');
    await tap(tester, 'Connect');
    looked.completeError(const LinkFailure(code: 'not_org'));
    await pumpFrames(tester);
    expect(
      find.text("That's not a Claktory code or an organization's link."),
      findsOneWidget,
    );
    await tap(tester, 'Connect');
    expect(find.textContaining('Looking up'), findsNothing);
  });

  testWidgets('Join an organization, from the first screen: its own page, '
      'the field focused, Paste filling it, then Join; Back returns to the '
      'form with the link, then to the first screen', (tester) async {
    await start(tester, pastStart: false);
    final clipboard = <String>['https://acme.claktory.com/join'];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      SystemChannels.platform,
      (call) async =>
          call.method == 'Clipboard.getData' ? {'text': clipboard.first} : null,
    );
    addTearDown(
      () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        null,
      ),
    );
    await tap(tester, 'Join an organization');
    expect(find.text('Send me the link'), findsNothing);
    expect(find.text('Link'), findsOneWidget);
    expect(find.text('Paste the link your organization gave you.'), findsOne);
    final field = find.byType(EditableText);
    expect(tester.widget<EditableText>(field).focusNode.hasFocus, isTrue);
    // Nothing to continue with yet, and nothing said while typing a name.
    await paste(tester, 'acme');
    expect(find.textContaining("That's not"), findsNothing);
    await tap(tester, 'Continue');
    expect(lookups, 0);

    await tap(tester, 'Paste');
    expect(
      tester.widget<EditableText>(field).controller.text,
      'https://acme.claktory.com/join',
    );
    await tap(tester, 'Continue');
    expect(lookups, 1);
    looked.complete(_acme);
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsOneWidget);

    await tester.tap(find.bySemanticsLabel('Back'));
    await pumpFrames(tester);
    expect(find.text('Join an organization'), findsOneWidget);
    expect(
      tester.widget<EditableText>(find.byType(EditableText)).controller.text,
      'https://acme.claktory.com/join',
    );
    await tester.tap(find.bySemanticsLabel('Back'));
    await pumpFrames(tester);
    expect(find.text('Send me the link'), findsOneWidget);
  });

  testWidgets('Join names the domain only where the link vouches for it: '
      'its host is that domain or under it', (tester) async {
    for (final (host, named) in [
      ('https://join.acme.com/join', true),
      ('https://acme.com/join', true),
      ('https://acme-join.example/join', false),
      ('https://acme.claktory.com/join', false),
    ]) {
      await start(tester, pastStart: false);
      PairScreen.openJoin(Uri.parse(host));
      await pumpFrames(tester);
      looked.complete(
        LinkAnswer(
          link: Uri.parse(host),
          name: 'Acme',
          domain: 'ACME.com',
          org: _org,
          enroll: 'ab' * 32,
        ),
      );
      await pumpFrames(tester);
      expect(find.text('Join Acme'), findsOneWidget, reason: host);
      if (named) {
        expect(
          find.text('Sign in with your acme\u200B.com Google account.'),
          findsOneWidget,
          reason: host,
        );
      } else {
        expect(
          find.text('Sign in with your Google account.'),
          findsOneWidget,
          reason: host,
        );
        expect(
          find.textContaining(
            RegExp(r'acme\u200B?\.com', caseSensitive: false),
          ),
          findsNothing,
          reason: host,
        );
      }
    }
  });

  testWidgets('the form looks its link up in place: the field stays, '
      'Looking up under it and Continue dimmed; a link changed meanwhile '
      'drops the answer', (tester) async {
    await start(tester, pastStart: false);
    await tap(tester, 'Join an organization');
    await paste(tester, 'acme.claktory.com');
    await tap(tester, 'Continue');
    expect(find.text('Join an organization'), findsOneWidget);
    expect(
      find.text(breakingAtDots('Looking up acme.claktory.com…')),
      findsOneWidget,
    );
    final go = find.ancestor(
      of: find.text('Continue'),
      matching: find.byType(Button),
    );
    expect(tester.widget<Button>(go).onPressed, isNull);
    // A typo fixed while it's asked: that answer is dropped.
    await paste(tester, 'acme.claktory.co');
    expect(find.textContaining('Looking up'), findsNothing);
    expect(tester.widget<Button>(go).onPressed, isNotNull);
    looked.complete(_acme);
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsNothing);
    expect(find.text('Join an organization'), findsOneWidget);
    looked = Completer();
    await paste(tester, 'acme.claktory.com');
    await tap(tester, 'Continue');
    looked.complete(_acme);
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsOneWidget);
    expect(lookups, 2);
  });

  const invite =
      'Join Acme on Claktory: open https://acme.claktory.com/join and sign in '
      'with your acme.com Google account.';

  testWidgets('a whole invite pasted in the code field is looked up by its '
      'link', (tester) async {
    await start(tester);
    await paste(tester, invite);
    await tap(tester, 'Connect');
    expect(
      find.text(breakingAtDots('Looking up acme.claktory.com…')),
      findsOneWidget,
    );
    expect(lookedUp, [Uri.parse('https://acme.claktory.com/join')]);
    looked.complete(_acme);
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsOneWidget);
  });

  testWidgets("a whole invite pasted in Join an organization's form is "
      "looked up by its link; words with another site's link aren't", (
    tester,
  ) async {
    await start(tester, pastStart: false);
    await tap(tester, 'Join an organization');
    await paste(tester, 'Our docs: https://example.com/join and acme.com.');
    await tap(tester, 'Continue');
    expect(find.textContaining('Looking up'), findsNothing);
    expect(lookups, 0);

    await paste(tester, invite);
    await tap(tester, 'Continue');
    expect(
      find.text(breakingAtDots('Looking up acme.claktory.com…')),
      findsOneWidget,
    );
    expect(lookedUp, [Uri.parse('https://acme.claktory.com/join')]);
    looked.complete(_acme);
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsOneWidget);
  });

  testWidgets("at the largest text, Join's words scroll above Sign in with "
      'Google, a hairline over it while they run under', (tester) async {
    await start(tester, size: _se, textScale: _ax5, pastStart: false);
    PairScreen.openJoin(Uri.parse('https://join.acme.com/join'));
    await pumpFrames(tester);
    looked.complete(
      LinkAnswer(
        link: Uri.parse('https://join.acme.com/join'),
        name: 'Acme',
        domain: 'acme.com',
        org: _org,
        enroll: 'ab' * 32,
      ),
    );
    await pumpFrames(tester);
    final hairline = find.byKey(const ValueKey('foot-hairline'));
    Color line() => tester.widget<Container>(hairline).color!;
    expect(line().a, greaterThan(0), reason: 'words run under the foot');
    final words = find.text('Sign in with your acme\u200B.com Google account.');
    await tester.ensureVisible(words);
    await pumpFrames(tester);
    final button = tester.getRect(find.byType(GoogleSignInButton));
    expect(tester.getRect(words).bottom, lessThanOrEqualTo(button.top));
    // Scrolled to the end, nothing runs under it any more.
    await tester.drag(
      find.byType(SingleChildScrollView).last,
      const Offset(0, -2000),
    );
    await pumpFrames(tester);
    expect(line().a, 0);
  });

  testWidgets("a link from the form that isn't reached comes back to the "
      "form saying so, with Try again; one that isn't an organization's "
      "can't be joined", (tester) async {
    await start(tester, pastStart: false);
    await tap(tester, 'Join an organization');
    await paste(tester, 'acme.claktory.com');
    await tap(tester, 'Continue');
    looked.completeError(
      const LinkFailure(code: 'unreachable', unreachable: true),
    );
    await pumpFrames(tester);
    expect(
      find.text(
        "Can't reach acme.claktory.com. Check your connection and try again.",
      ),
      findsOneWidget,
    );
    looked = Completer();
    await tap(tester, 'Try again');
    expect(lookups, 2);
    looked.completeError(const LinkFailure(code: 'not_org'));
    await pumpFrames(tester);
    expect(find.text('Join an organization'), findsOneWidget);
    expect(
      find.text("That's not a Claktory code or an organization's link."),
      findsOneWidget,
    );
    await tap(tester, 'Continue');
    expect(lookups, 2);
    // Not a link at all.
    await paste(tester, 'acme claktory.com');
    expect(find.text("That's not an organization's link."), findsOneWidget);
  });

  testWidgets('a Claktory code given in the form asks to connect, as a '
      'pasted one does', (tester) async {
    await start(tester, pastStart: false);
    await tap(tester, 'Join an organization');
    await paste(tester, 'factory://?t=${'a' * 64}&name=mac-mini&e=${'c' * 64}');
    await tap(tester, 'Continue');
    expect(find.text('Connect to this Claktory?'), findsOneWidget);
    expect(lookups, 0);
  });

  testWidgets('Sign in with your email instead, from the form, signs in', (
    tester,
  ) async {
    await start(tester, pastStart: false);
    await tap(tester, 'Join an organization');
    await tap(tester, 'Sign in with your email instead');
    expect(find.byKey(const ValueKey('device-email')), findsOneWidget);
  });

  testWidgets('a tapped link opens Join at once, a newer one replaces it, '
      'and Back goes to the first screen', (tester) async {
    await start(tester, pastStart: false);
    expect(
      PairScreen.openJoin(Uri.parse('https://beta.claktory.com/join')),
      isTrue,
    );
    await pumpFrames(tester);
    expect(
      find.text(breakingAtDots('Looking up beta.claktory.com…')),
      findsOne,
    );
    looked = Completer();
    PairScreen.openJoin(Uri.parse('https://acme.claktory.com/join'));
    await pumpFrames(tester);
    expect(
      find.text(breakingAtDots('Looking up acme.claktory.com…')),
      findsOne,
    );
    looked.complete(_acme);
    await pumpFrames(tester);
    expect(find.text('Join Acme'), findsOneWidget);
    expect(link.asked, isEmpty, reason: 'nothing goes on by itself');
    await tester.tap(find.bySemanticsLabel('Back'));
    await pumpFrames(tester);
    expect(find.text('Send me the link'), findsOneWidget);
  });

  testWidgets('a tapped claktory.com/join, with no organization in it, '
      'opens Join an organization with the link field empty, looking '
      'nothing up', (tester) async {
    await start(tester, pastStart: false);
    expect(PairScreen.openJoin(Uri.parse('https://claktory.com/join')), isTrue);
    await pumpFrames(tester);
    expect(find.text('Paste the link your organization gave you.'), findsOne);
    expect(lookups, 0);
    final field = tester.widget<EditableText>(find.byType(EditableText).last);
    expect(field.controller.text, isEmpty);
    await tester.tap(find.bySemanticsLabel('Back'));
    await pumpFrames(tester);
    expect(find.text('Send me the link'), findsOneWidget);
  });

  for (final (phone, size) in [('se', _se), ('promax', _proMax)]) {
    for (final scale in [1.0, _ax5]) {
      testWidgets('$phone at ${scale}x: the first screen and Join an '
          'organization, nothing cut off, Continue on screen', (tester) async {
        await start(tester, size: size, textScale: scale, pastStart: false);
        await _shot(tester, '$phone-$scale-start');
        expect(tester.takeException(), isNull);
        await tap(tester, 'Join an organization');
        await paste(tester, 'acme.claktory.com');
        await _shot(tester, '$phone-$scale-link-form');
        expect(tester.takeException(), isNull);
        await tester.ensureVisible(find.text('Continue'));
        await pumpFrames(tester);
        final go = tester.getRect(find.text('Continue'));
        expect(go.bottom, lessThanOrEqualTo(size.height));
        expect(go.right, lessThanOrEqualTo(size.width));
      });

      testWidgets('$phone at ${scale}x: Join and waiting, nothing cut off, '
          'Sign in with Google on screen', (tester) async {
        await start(tester, size: size, textScale: scale);
        await paste(tester, 'acme.claktory.com');
        await _shot(tester, '$phone-$scale-field');
        await tap(tester, 'Connect');
        await _shot(tester, '$phone-$scale-looking-up');
        looked.complete(_acme);
        await pumpFrames(tester);
        expect(tester.takeException(), isNull);
        await _shot(tester, '$phone-$scale-join');
        expectBreaksOnlyAtDots(tester, 'acme.claktory.com');
        final button = tester.getRect(find.byType(GoogleSignInButton));
        expect(button.bottom, lessThanOrEqualTo(size.height));
        expect(button.top, greaterThan(size.height / 2));

        await tester.tap(find.byType(GoogleSignInButton));
        await pumpFrames(tester);
        google.complete(_token('ana@gmail.com'));
        await pumpFrames(tester);
        await _shot(tester, '$phone-$scale-joining');
        link.answer.completeError(const LinkFailure(code: 'not_admitted'));
        await pumpFrames(tester);
        expect(tester.takeException(), isNull);
        await _shot(tester, '$phone-$scale-refused');
        expectBreaksOnlyAtDots(tester, "ana@gmail.com can't join Acme");

        google = Completer();
        link.answer = Completer()..complete('{"state":"waiting"}');
        await tap(tester, 'Use another account');
        google.complete(_token('ana@acme.com'));
        await pumpFrames(tester);
        expect(find.textContaining('Waiting for Acme'), findsOneWidget);
        expect(tester.takeException(), isNull);
        await _shot(tester, '$phone-$scale-waiting');
      });
    }
  }
}
