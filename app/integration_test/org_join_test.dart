// Joins an organization from an iPhone (the Simulator) end to end: the
// organization's link pasted in Add a Claktory, Join, Sign in with Google
// through claktory-qa's stand-in issuer (never Google), the organization's
// Claktory letting the phone in, its place opening, and an agent there
// answering a message.
//
// It needs, on this Mac:
//   claktory-qa's organization fixture: a disposable organization
//   Claktory, its link answered on loopback, the stand-in issuer for the
//   iPhone's callback, a loopback lookup and relay, and one agent:
//     cargo build --locked -p claktory-qa --features org-fixture
//     CLAKTORY_QA_ROOT=$(mktemp -d) target/debug/claktory-qa org-up --secs 900
//   Its readiness JSON line gives LINK (link) and ISSUER (issuer).
//
// Then, on the iPhone 16 Pro Simulator, with the app and what it kept
// erased first (the organizations it joined stay in the keychain when the
// app goes: `xcrun simctl uninstall booted com.claktory.app.debug`, then
// `xcrun simctl keychain booted reset`):
//
//   cd app && flutter test integration_test/org_join_test.dart -d <simulator> \
//     --dart-define=LINK='http://127.0.0.1:…/' \
//     --dart-define=ISSUER='http://127.0.0.1:…' [--dart-define=AGENT=Rivet] \
//     [--dart-define=REPLY='OK: Org QA fixture'] [--dart-define=APPROVAL=on] \
//     [--dart-define=PERSONA=member]
//
// With the fixture started with --approval on, pass APPROVAL=on: the run
// ends at the waiting page. A fresh org-up lets each identity in on two
// devices, and every run is a new device: start it again after two.
//
// On an iPad Simulator the same command runs the iPad's steps
// (org_join_ipad.dart, whose header says which).
//
// On an Android emulator (Dev debug build), with the fixture started with
//   --redirect-uri http://127.0.0.1:0/oauth2redirect
// forward the four ports in its readiness line (link, issuer, lookup,
// relay):
//   adb -s emulator-5570 reverse tcp:PORT tcp:PORT   (once per port)
// past Chrome's first-run screens:
//   adb shell 'echo "chrome --disable-fre --no-default-browser-check --no-first-run" > /data/local/tmp/chrome-command-line'
//   adb shell am set-debug-app --persistent com.android.chrome
//   cd app && flutter test integration_test/org_join_test.dart -d emulator-5570 \
//     --flavor dev --dart-define=LINK=… --dart-define=ISSUER=…
//
// The stand-in signs in as its default identity, cto@org.example.test, or
// with PERSONA=cto or PERSONA=member as cto@ or member@org.example.test,
// asked for as Google's login_hint, which the app's native sign-in sends
// (an admin, then a member, one run each against the same organization);
// any other PERSONA fails the run, and so does PERSONA with APPROVAL=on.
// The organization decides whether it's let in. Only a debug build takes the
// stand-in issuer: a release build signs in with Google alone.
//
// iOS asks "Wants to Use … to Sign In" before its sign-in sheet, which a
// test can't tap: the test has the app's native sign-in follow the
// stand-in's redirect itself ("follow", Debug builds on loopback only),
// checking the callback and exchanging the code as from the sheet.
// Notifications' why, which comes before iOS's own prompt, is set aside
// with a swipe down for the same reason (or pass
// --dart-define=PUSH_ASK=false, so it never asks).
// It holds the agent's reply on screen for 20 seconds before it ends; for
// screenshots of each step take them every second or two while it runs
// (`xcrun simctl io booted screenshot …`).
import 'package:factory_app/main.dart' as app;
import 'package:factory_app/name_step.dart' show NameStep;
import 'package:factory_app/org/google_sign_in.dart' show testGoogleEndpoints;
import 'package:factory_app/scope.dart';
import 'package:factory_app/sidebar.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';

import 'org_join_ipad.dart';
import 'phone_test.dart' show hold, waitFor;

const _link = String.fromEnvironment('LINK');
const _issuer = String.fromEnvironment('ISSUER');
const _agent = String.fromEnvironment('AGENT', defaultValue: 'Rivet');

/// Which of the stand-in issuer's synthetic identities signs in; empty for
/// its default.
const _persona = String.fromEnvironment('PERSONA');

/// The identities PERSONA may name, as the stand-in issuer knows them.
const _personas = {
  'cto': 'cto@org.example.test',
  'member': 'member@org.example.test',
};

/// The fixture's --approval: "on" stops at the waiting page.
const _approval = String.fromEnvironment('APPROVAL', defaultValue: 'off');

/// What the fixture's agent answers every message with (its qa-model).
const _reply = String.fromEnvironment(
  'REPLY',
  defaultValue: 'OK: Org QA fixture',
);

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('joins an organization from its link, signs in, opens its '
      'place and gets an agent there to reply', (tester) async {
    expect(_link, isNotEmpty, reason: 'pass --dart-define=LINK=…');
    expect(_issuer, isNotEmpty, reason: 'pass --dart-define=ISSUER=…');
    final issuer = Uri.parse(_issuer);
    if (_persona.isNotEmpty) {
      expect(
        _personas.keys,
        contains(_persona),
        reason: 'PERSONA is one of ${_personas.keys.join(', ')}',
      );
      expect(
        _loopback(issuer),
        isTrue,
        reason: "PERSONA is only for the fixture's issuer on loopback",
      );
      // The waiting page shows no identity to check it against.
      expect(_approval, 'off', reason: 'PERSONA runs with APPROVAL=off');
    }
    testGoogleEndpoints = (
      authorize: issuer.resolve('/authorize'),
      token: issuer.resolve('/token'),
    );
    // The sign-in's own native code, told to follow the stand-in's
    // redirect itself (a Debug build only, on loopback only): the test
    // can't tap iOS's "Wants to Use … to Sign In".
    final messenger = tester.binding.defaultBinaryMessenger;
    final native = MethodChannel(
      'factory/google',
      const StandardMethodCodec(),
      messenger.delegate,
    );
    // PERSONA's identity, asked for only of the stand-in issuer on
    // loopback, and only when the app asks for none itself. With PERSONA,
    // a sign-in anywhere else never reaches the native side: it's refused,
    // and the run fails once it ends.
    var personaRefused = false;
    var personaAsked = false;
    Future<Object?> signIn(Map<Object?, Object?> args) async {
      final forwarded = {...args, 'follow': true};
      if (_persona.isEmpty) return native.invokeMethod('idToken', forwarded);
      if (!_loopback(issuer) ||
          args['authorize'] != issuer.resolve('/authorize').toString() ||
          args['token'] != issuer.resolve('/token').toString()) {
        personaRefused = true;
        throw PlatformException(code: 'persona', message: _personaRefusal);
      }
      final hint = args['loginHint'];
      if (hint is String && hint.isNotEmpty) {
        return native.invokeMethod('idToken', forwarded);
      }
      personaAsked = true;
      return native.invokeMethod('idToken', {
        ...forwarded,
        'loginHint': _personas[_persona],
      });
    }

    messenger.setMockMethodCallHandler(
      const MethodChannel('factory/google'),
      (call) => call.method == 'idToken'
          ? signIn(call.arguments as Map<Object?, Object?>)
          : native.invokeMethod<Object?>(call.method, call.arguments),
    );
    addTearDown(() {
      if (personaRefused) fail(_personaRefusal);
    });
    addTearDown(
      () => messenger.setMockMethodCallHandler(
        const MethodChannel('factory/google'),
        null,
      ),
    );
    await expectOrientation(tester);
    await app.main();
    await tester.pump(const Duration(seconds: 1));

    // A phone with no Claktory: Join an organization, from the first
    // screen, and the link pasted into its form.
    for (var i = 0; i < 100; i++) {
      final join = find.text('Join an organization').hitTestable();
      if (join.evaluate().isNotEmpty) {
        await tester.tap(join.first);
        break;
      }
      await tester.pump(const Duration(milliseconds: 200));
    }
    for (var i = 0; i < 25; i++) {
      if (find.byType(EditableText).evaluate().isNotEmpty) break;
      await tester.pump(const Duration(milliseconds: 200));
    }
    await tester.enterText(find.byType(EditableText).last, _link);
    await tester.pump();
    await tester.tap(find.text('Continue'));

    // The link's answer: Join, with the organization's name.
    final String join;
    if (onIPad(tester)) {
      join = await atJoinOnIPad(tester);
    } else {
      await waitFor(tester, find.textContaining('Join '));
      join =
          (find.textContaining('Join ').evaluate().first.widget as Text).data!;
    }
    final org = join.replaceFirst('Join ', '');
    // ignore: avoid_print
    print('join page: $join');
    await tester.tap(find.text('Sign in with Google'));

    // With the fixture's approval on, the device waits for an admin: the
    // waiting page, and the run ends there.
    if (_approval == 'on') {
      await waitingPage(tester, org);
      await hold(tester, seconds: 10);
      return;
    }

    // Signed in, the organization answers: in, its place opens (the
    // phone shows a Claktory's list, then its agents).
    final ipad = onIPad(tester);
    final Element window;
    if (ipad) {
      window = await signedInOnIPad(tester);
    } else {
      // Its window: the first launch's name step, or the drawer.
      final shown = find.byWidgetPredicate(
        (widget) => widget is Sidebar || widget is NameStep,
      );
      await waitFor(tester, shown, timeout: const Duration(minutes: 2));
      window = tester.element(shown.first);
    }
    expect(find.textContaining("can't join"), findsNothing);
    final scope = AppScope.scope(window);
    expect(scope.connections.orgs.all, isNotEmpty);
    final email = scope.connections.orgs.all.single.email;
    // ignore: avoid_print
    print('joined: $email');
    if (_persona.isNotEmpty) {
      expect(personaAsked, isTrue, reason: "PERSONA's identity was asked for");
      expect(email, _personas[_persona]);
    }

    if (ipad) {
      // It answers the name step wherever that shows.
      await openPlaceOnIPad(tester, org, _agent);
    } else {
      // Until the conversation's field shows: the name step when the
      // organization's Claktory asks it, and the agent picked from the
      // drawer, in whichever order they come.
      final row = find
          .descendant(of: find.byType(Sidebar), matching: find.text(_agent))
          .hitTestable();
      final field = find.byType(EditableText).hitTestable();
      final name = find.text("What's your name?").hitTestable();
      final asks = find.text('Know when an agent needs you').hitTestable();
      final until = DateTime.now().add(const Duration(minutes: 2));
      while (field.evaluate().isEmpty ||
          asks.evaluate().isNotEmpty ||
          name.evaluate().isNotEmpty ||
          row.evaluate().isNotEmpty) {
        if (DateTime.now().isAfter(until)) {
          // ignore: avoid_print
          print(
            'on screen: ${find.byType(Text).hitTestable().evaluate().map((e) => (e.widget as Text).data).toList()}',
          );
          fail('No conversation with $_agent');
        }
        if (asks.evaluate().isNotEmpty) {
          // Notifications' why, before iOS's own prompt, which a test
          // can't answer: set aside, as a swipe down does.
          await tester.drag(asks.first, const Offset(0, 800));
          await tester.pump(const Duration(seconds: 1));
        } else if (name.evaluate().isNotEmpty) {
          await _name(tester);
        } else if (row.evaluate().isNotEmpty) {
          await tester.tap(row.first);
          // The drawer closes over its own animation: tapping its row
          // again as it goes would only catch it.
          await waitFor(
            tester,
            row,
            gone: true,
            timeout: const Duration(seconds: 15),
          );
        } else {
          final menu = find.bySemanticsLabel('Menu').hitTestable();
          if (menu.evaluate().isNotEmpty &&
              find.text(_agent).evaluate().isNotEmpty) {
            await tester.tap(menu.last);
          }
          await tester.pump(const Duration(milliseconds: 500));
        }
      }
    }
    // The empty message box shows the mic; Send comes with words.
    await tester.enterText(
      find.byType(EditableText).hitTestable().last,
      'This is a test from the iPhone app, joined to the organization.',
    );
    await tester.pump();
    await tester.tap(find.bySemanticsLabel('Send').last);
    await waitFor(
      tester,
      find.text(_reply, findRichText: true),
      timeout: const Duration(minutes: 2),
    );
    await hold(tester, seconds: 20);
  });
}

/// The first launch's name step, when it shows: a name, then Continue.
/// Whatever comes over it meanwhile (notifications' sheet) leaves it for
/// the caller's next turn.
Future<void> _name(WidgetTester tester) async {
  final step = find.byType(NameStep);
  final field = find
      .descendant(of: step, matching: find.byType(EditableText))
      .hitTestable();
  if (field.evaluate().isEmpty) return;
  if ((field.evaluate().first.widget as EditableText).controller.text !=
      'Ana') {
    await tester.enterText(field.first, 'Ana');
  }
  await tester.pump(const Duration(milliseconds: 500));
  final go = find
      .descendant(of: step, matching: find.text('Continue'))
      .hitTestable();
  if (go.evaluate().isEmpty) return;
  await tester.tap(go.first);
  await tester.pump(const Duration(seconds: 1));
}

/// Why a PERSONA run's sign-in went no further, without where it went.
const _personaRefusal =
    "PERSONA is only for the fixture's loopback issuer: a sign-in elsewhere "
    'was refused';

/// Whether [issuer] is on this machine's loopback, plain http, as the
/// stand-in issuer is.
bool _loopback(Uri issuer) =>
    issuer.scheme == 'http' &&
    const {'127.0.0.1', 'localhost', '::1'}.contains(issuer.host);
