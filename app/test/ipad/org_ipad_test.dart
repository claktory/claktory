// Organizations on an iPad: the rail's group after the person's own
// Claktories, a tile's touch-and-hold form naming its organization, the
// waiting page, Join as a state of the Add a Claktory sheet, and Accounts
// in Settings → This iPad, in full windows both ways up, a Split View half
// and at the largest text. With SHOTS set, PNGs of each:
//   SHOTS=/tmp/org flutter test test/ipad/org_ipad_test.dart
// test-bundle: alone (loads the app's fonts)
import 'dart:io';
import 'dart:ui' as ui;

import 'dart:async';
import 'dart:convert';

import 'package:factory_app/connections.dart';
import 'package:factory_app/controls.dart' show Button, showModal;
import 'package:factory_app/drafts.dart';
import 'package:factory_app/identity.dart' show Palette;
import 'package:factory_app/main.dart';
import 'package:factory_app/org/google_button.dart' show GoogleSignInButton;
import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/org/join_words.dart' show breakingAtDots;
import 'package:factory_app/org/enroll.dart';
import 'package:factory_app/org/join_view.dart'
    show OrgJoinDialog, showOrgWaiting;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/rail.dart' show DeviceDrafts;
import 'package:factory_app/ipad/pair_step.dart' show IPadPairStep;
import 'package:factory_app/phone.dart' show PairScreen;
import 'package:factory_app/scope.dart' show AppPage, AppScope;
import 'package:flutter/rendering.dart' show OffsetLayer;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import '../pair_start.dart' show pastPairStart;
import '../phone_sizes_test.dart' show loadGeist;
import 'as_ipad.dart';
import 'window_fixtures.dart' show TextFactor;

const _org = 'QUNNRV9PUkdBTklaQVRJT05fS0VZX19fX19fX19fX18';
const _sales =
    'aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111';
const _ops = 'bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222';
const _acmeAt = 'Acme (acme.claktory.com)';

OrgIdentity _acme({OrgState state = OrgState.admitted}) => OrgIdentity(
  answer: LinkAnswer(
    link: Uri.parse('https://acme.claktory.com'),
    name: 'Acme',
    domain: 'acme.com',
    org: _org,
    enroll: 'e' * 64,
    relays: const ['https://relay.acme.example/'],
    google: const {
      'apple': 'apple.apps.googleusercontent.com',
      'android_web': 'web.apps.googleusercontent.com',
      'desktop': 'desktop.apps.googleusercontent.com',
    },
  ),
  email: 'ana@acme.com',
  deviceKey: '7' * 64,
  pass: state == OrgState.admitted ? 'the pass' : '',
);

const _studio = RemoteFactory(
  code: 'factory://studio',
  host: '192.168.1.20',
  port: 7420,
  token: 't',
  fingerprint: 'ff',
  name: 'Studio',
  endpointId: 'cccc',
);

Finder _labeled(String label) => find.byWidgetPredicate(
  (w) => w is Semantics && w.properties.label == label,
);

Future<void> _shot(WidgetTester tester, String name) async {
  final folder = Platform.environment['SHOTS'];
  if (folder == null) return;
  final boundary = tester.binding.renderViews.first;
  final layer = boundary.debugLayer! as OffsetLayer;
  final image = await tester.runAsync(
    () => layer.toImage(Offset.zero & boundary.size, pixelRatio: 1),
  );
  final bytes = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.png),
  );
  await tester.runAsync(
    () =>
        File('$folder/$name.png')
            .writeAsBytes(bytes!.buffer.asUint8List(), flush: true),
  );
}

/// An organization's Claktory that keeps this device waiting: it never
/// answers.
class _Waiting implements OrgLink {
  @override
  String newDeviceKey() => 'key';

  @override
  String endpointHex(String deviceKey) => 'endpoint';

  @override
  Future<String> request({
    required LinkAnswer answer,
    required String deviceKey,
    required String method,
    required String body,
    String? ticket,
    String? pass,
  }) => Completer<String>().future;

  @override
  bool passHolds(String pass, String org, String deviceKey) => false;
}

/// An organization's Claktory that puts every device that joins in
/// waiting.
class _Waits implements OrgLink {
  @override
  String newDeviceKey() => 'key';

  @override
  String endpointHex(String deviceKey) => 'endpoint';

  @override
  Future<String> request({
    required LinkAnswer answer,
    required String deviceKey,
    required String method,
    required String body,
    String? ticket,
    String? pass,
  }) async => '{"state":"waiting"}';

  @override
  bool passHolds(String pass, String org, String deviceKey) => false;
}

/// Google's ID token naming [email], as far as the app reads one.
String _token(String email) =>
    'h.${base64Url.encode(utf8.encode(jsonEncode({'email': email}))).replaceAll('=', '')}.s';

/// The rail, opening the sidebar over the content where the window
/// doesn't show it beside.
Future<void> _rail(WidgetTester tester) async {
  if (_labeled('Studio').evaluate().isNotEmpty) return;
  await tester.tap(_labeled('Show sidebar'));
  await pumpFrames(tester);
}

/// A window of the iPad app, the person's Studio paired and Acme joined
/// (or waiting); the Claktories it opened by name.
class _App {
  late Connections connections;
  final backends = <String, RecordingBackend>{};

  RecordingBackend of(String name) => backends.entries
      .firstWhere((entry) => entry.value.target?.name == name)
      .value;

  Future<void> show(
    WidgetTester tester, {
    Size size = const Size(1366, 1024),
    double text = TextFactor.standard,
    OrgState state = OrgState.admitted,
  }) async {
    asIPad();
    await tester.runAsync(loadGeist);
    tester.view.physicalSize = size;
    tester.view.devicePixelRatio = 1;
    tester.view.display.size = size;
    tester.view.display.devicePixelRatio = 1;
    tester.platformDispatcher.textScaleFactorTestValue = text;
    addTearDown(tester.view.reset);
    addTearDown(tester.view.display.reset);
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final orgs = OrgIdentities(
      MemoryOrgIdentityStore(),
      reach: (identity) async => const OrgPlaces(
        serial: 1,
        person: 'ana@acme.com',
        places: [
          OrgPlace(endpoint: _sales, name: 'Sales'),
          OrgPlace(endpoint: _ops, name: 'Ops'),
        ],
      ),
    );
    await tester.runAsync(() => orgs.keep(_acme(state: state)));
    connections = Connections(
      MemoryConnectionStorage(),
      null,
      null,
      null,
      null,
      orgs,
    )..askStatus = (_) async => null;
    connections.add(_studio);
    await tester.pumpWidget(
      FactoryApp(
        drafts: DeviceDrafts(MemoryDraftStorage()),
        connections: connections,
        open: (target) {
          final backend = RecordingBackend()..connectTo(target);
          backend.workspace.apply(
            Workspace(
              settings: Settings(userName: 'Matt', name: target?.name ?? ''),
              agents: [
                Agent(
                  id: 'rivet',
                  name: 'Rivet',
                  role: 'Admin',
                  modelAvailable: true,
                ),
              ],
            ),
          );
          return backends[target?.code ?? ''] = backend;
        },
        localBackend: false,
      ),
    );
    await pumpFrames(tester);
  }
}

void main() {
  const windows = {
    '13-landscape': Size(1366, 1024),
    '13-portrait': Size(1024, 1366),
    '11-portrait': Size(834, 1194),
    'split-half': Size(678, 1024),
  };
  for (final MapEntry(key: name, value: size) in windows.entries) {
    testWidgets("$name: the rail shows Acme's Claktories after the person's "
        'own, each named with Acme, and a tap opens one', (tester) async {
      final app = _App();
      await app.show(tester, size: size);
      await _rail(tester);
      expect(_labeled('Studio'), findsOneWidget);
      expect(_labeled('Sales · $_acmeAt'), findsOneWidget);
      expect(_labeled('Ops · $_acmeAt'), findsOneWidget);
      final studio = tester.getCenter(_labeled('Studio')).dy;
      final sales = tester.getCenter(_labeled('Sales · $_acmeAt')).dy;
      expect(studio < sales, isTrue);
      await _shot(tester, 'org-rail-$name');

      await tester.tap(_labeled('Sales · $_acmeAt'));
      await pumpFrames(tester);
      expect(app.connections.current?.name, 'Sales');
      expect(tester.takeException(), isNull);
      await _shot(tester, 'org-opened-$name');
    });
  }

  for (final (name, size, text) in [
    ('13-landscape', const Size(1366, 1024), TextFactor.standard),
    ('11-portrait-ax5', const Size(834, 1194), TextFactor.ax5),
  ]) {
    testWidgets('$name: the waiting page shows whole in its dialog, its '
        'way out in reach', (tester) async {
      final app = _App();
      await app.show(tester, size: size, text: text, state: OrgState.waiting);
      await _rail(tester);
      expect(
        _labeled('$_acmeAt · Waiting for Acme to allow this iPad'),
        findsOneWidget,
      );
      final identity = app.connections.orgs.all.single;
      unawaited(
        showOrgWaiting(
          tester.element(find.text('Select an agent')),
          identity,
          enrollment: (identities) async => Enrollment(
            link: _Waiting(),
            identities: identities,
            deviceName: "Ana's iPad",
            platform: 'ios',
          ),
        ),
      );
      await pumpFrames(tester);
      await _shot(tester, 'org-waiting-$name');
      expect(tester.takeException(), isNull);
      expect(find.text('Waiting for Acme to allow this iPad'), findsOneWidget);
      final remove = find.text('Remove from this iPad…');
      await tester.scrollUntilVisible(
        remove,
        100,
        scrollable: find
            .ancestor(
              of: find.text('Waiting for Acme to allow this iPad'),
              matching: find.byType(Scrollable),
            )
            .first,
      );
      await tester.tap(remove);
      await pumpFrames(tester);
      expect(find.text('Remove Acme from this iPad?'), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
    });
  }

  for (final (name, size, text) in [
    ('11-portrait', const Size(834, 1194), TextFactor.standard),
    ('split-half-ax5', const Size(678, 1024), TextFactor.ax5),
  ]) {
    testWidgets('$name: Settings → This iPad lists Acme with Sign out', (
      tester,
    ) async {
      final app = _App();
      await app.show(tester, size: size, text: text);
      AppScope.scope(tester.element(find.text('Select an agent'))).page.value =
          AppPage.settings;
      await pumpFrames(tester);
      final row = find.text(
        breakingAtDots(
          'acme.claktory.com · ana@acme.com · Signed in with Google',
        ),
      );
      await revealInSettings(tester, row, section: 'device');
      expect(row, findsOneWidget);
      expect(tester.takeException(), isNull);
      await _shot(tester, 'org-settings-$name');
      await tester.tap(find.text('Sign out of Acme…'));
      await pumpFrames(tester);
      await _shot(tester, 'org-signout-$name');
      expect(tester.takeException(), isNull);
      expect(find.text('Sign out of Acme on this iPad?'), findsOneWidget);
      await tester.tap(find.text('Sign out'));
      await tester.runAsync(pumpEventQueue);
      await pumpFrames(tester);
      expect(app.connections.orgs.all, isEmpty);
    });
  }

  for (final (name, size, text) in [
    ('13-landscape', const Size(1366, 1024), TextFactor.standard),
    ('split-half-ax5', const Size(678, 1024), TextFactor.ax5),
  ]) {
    testWidgets('$name: Join shows whole in its sheet, with Google\'s button', (
      tester,
    ) async {
      final app = _App();
      await app.show(tester, size: size, text: text);
      unawaited(
        showModal(
          tester.element(find.text('Select an agent')),
          (context, close) =>
              OrgJoinDialog(answer: _acme().answer, close: close),
        ),
      );
      await pumpFrames(tester);
      await _shot(tester, 'org-join-$name');
      expect(tester.takeException(), isNull);
      expect(find.text('Join Acme'), findsOneWidget);
      // acme.claktory.com doesn't vouch for acme.com.
      expect(find.text('Sign in with your Google account.'), findsOneWidget);
    });
  }

  for (final (name, size, text) in [
    ('11-portrait', const Size(820, 1180), TextFactor.standard),
    ('13-landscape', const Size(1366, 1024), TextFactor.standard),
    ('11-portrait-ax5', const Size(820, 1180), TextFactor.ax5),
  ]) {
    testWidgets('$name: with no Claktory yet, a pasted link\'s Join is a '
        "dialog's width in the window's middle, Google's button under its "
        'words, and so is its waiting page', (tester) async {
      asIPad();
      await tester.runAsync(loadGeist);
      tester.platformDispatcher.textScaleFactorTestValue = text;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      final harness = Harness(Workspace(), localBackend: false);
      final looked = Completer<LinkAnswer>();
      await harness.show(
        tester,
        size: size,
        home: Builder(
          builder: (context) => ColoredBox(
            color: Palette.of(context).canvas,
            child: PairScreen(
              orgLookUp: (_) => looked.future,
              orgEnrollment: (identities) async => Enrollment(
                link: _Waits(),
                identities: identities,
                deviceName: "Ana's iPad",
                platform: 'ios',
                signIn: (client, {required nonce, loginHint}) async =>
                    _token('ana@acme.com'),
              ),
            ),
          ),
        ),
      );
      await pumpFrames(tester);
      await pastPairStart(tester, paste: true);
      await tester.enterText(
        find.byType(EditableText).last,
        'acme.claktory.com',
      );
      await tester.pump();
      await tester.ensureVisible(find.text('Connect'));
      await pumpFrames(tester);
      await tester.tap(find.text('Connect'));
      await pumpFrames(tester);
      looked.complete(_acme().answer);
      await pumpFrames(tester);
      await _shot(tester, 'org-first-join-$name');
      expect(tester.takeException(), isNull);
      expect(find.text('Join Acme'), findsOneWidget);
      final button = tester.getRect(find.byType(GoogleSignInButton));
      expect(button.width, lessThanOrEqualTo(460));
      expect(button.center.dx, moreOrLessEquals(size.width / 2, epsilon: 1));
      expect(button.bottom, lessThanOrEqualTo(size.height));
      if (text == TextFactor.standard) {
        final words = tester.getRect(
          find.text('Sign in with your Google account.'),
        );
        expect(button.top - words.bottom, lessThan(100));
      }

      await tester.ensureVisible(find.byType(GoogleSignInButton));
      await pumpFrames(tester);
      await tester.tap(find.byType(GoogleSignInButton));
      await tester.runAsync(pumpEventQueue);
      await pumpFrames(tester);
      await _shot(tester, 'org-first-waiting-$name');
      expect(tester.takeException(), isNull);
      expect(find.text('Waiting for Acme to allow this iPad'), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
    });
  }

  for (final (name, size, text) in [
    ('13-landscape', const Size(1366, 1024), TextFactor.standard),
    ('11-portrait', const Size(820, 1180), TextFactor.standard),
    ('13-landscape-ax5', const Size(1366, 1024), TextFactor.ax5),
    ('11-portrait-ax5', const Size(820, 1180), TextFactor.ax5),
  ]) {
    testWidgets('$name: with no Claktory yet, Join an organization is under '
        "Sign in with your email, and its form is a dialog's width in the "
        "window's middle, Continue in reach", (tester) async {
      asIPad();
      await tester.runAsync(loadGeist);
      tester.platformDispatcher.textScaleFactorTestValue = text;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      tester.view.physicalSize = size;
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      await tester.pumpWidget(
        FactoryApp(
          drafts: DeviceDrafts(MemoryDraftStorage()),
          connections: Connections(MemoryConnectionStorage()),
          open: (target) => RecordingBackend(localBackend: false),
          localBackend: false,
        ),
      );
      await pumpFrames(tester);
      expect(find.byType(IPadPairStep), findsOneWidget);
      await _shot(tester, 'org-first-screen-$name');
      expect(tester.takeException(), isNull);
      final email = find.text('Sign in with your email');
      final join = find.text('Join an organization');
      await tester.ensureVisible(join);
      await pumpFrames(tester);
      final emailAt = tester.getRect(email);
      final joinAt = tester.getRect(join);
      expect(joinAt.top, greaterThan(emailAt.bottom));
      expect(joinAt.bottom, lessThanOrEqualTo(size.height));
      expect(find.text('Scan or paste a code'), findsOneWidget);

      await tester.tap(join);
      await pumpFrames(tester);
      await _shot(tester, 'org-first-form-$name');
      expect(tester.takeException(), isNull);
      final go = find.text('Continue');
      await tester.ensureVisible(go);
      await pumpFrames(tester);
      final button = tester.getRect(
        find.ancestor(of: go, matching: find.byType(Button)).first,
      );
      final step = tester.getRect(find.byType(IPadPairStep));
      expect(button.width, lessThanOrEqualTo(460));
      expect(button.center.dx, moreOrLessEquals(step.center.dx, epsilon: 1));
      expect(button.bottom, lessThanOrEqualTo(size.height));
      expect(find.text('Paste'), findsOneWidget);
      void inOrder() {
        final go = tester.getRect(
          find
              .ancestor(
                of: find.text('Continue'),
                matching: find.byType(Button),
              )
              .first,
        );
        final instead = tester.getRect(
          find.text('Sign in with your email instead'),
        );
        expect(instead.top, greaterThanOrEqualTo(go.bottom));
      }

      inOrder();
      // The keyboard up: the field and Continue stay above it.
      tester.view.viewInsets = FakeViewPadding(
        bottom: size.height * 0.4 * tester.view.devicePixelRatio,
      );
      addTearDown(tester.view.resetViewInsets);
      await pumpFrames(tester);
      await tester.ensureVisible(go);
      await pumpFrames(tester);
      await _shot(tester, 'org-first-form-keyboard-$name');
      expect(tester.takeException(), isNull);
      await tester.ensureVisible(find.text('Sign in with your email instead'));
      await pumpFrames(tester);
      inOrder();
      await tester.ensureVisible(go);
      await pumpFrames(tester);
      expect(
        tester.getRect(go).bottom,
        lessThanOrEqualTo(size.height * 0.6 + 1),
      );
      await tester.pumpWidget(const SizedBox());
    });
  }
}
