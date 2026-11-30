// The iPad's steps in org_join_test.dart, which runs them when the
// Simulator is an iPad: Join, the waiting page and the organization's
// place as an iPad shows them, in the orientation the run asks for.
//
// The run's orientation: --dart-define=ORIENTATION=landscape (portrait
// unless given). iPadOS doesn't let an app that supports multitasking
// turn itself, so the run turns the Simulator first, and the test only
// checks it did. With the QA InkDriver (XCUIDevice), built once per
// Simulator:
//   xcodebuild build-for-testing -project <InkDriver.xcodeproj> \
//     -scheme InkDriver -destination id=$UDID -derivedDataPath $DD
//   UDID=… DD=… mt.sh 'orient:landscapeLeft'   ('orient:portrait' back)
// Each orientation is a run of its own with a fresh fixture. Below 600
// points wide (a Split View third) an iPad lays out as a phone, and the
// phone's steps apply.
import 'package:factory_app/controls.dart' show modalOpen;
import 'package:factory_app/identity.dart' show isPhoneLayout;
import 'package:factory_app/mobile/device.dart' show Idiom, deviceCapabilities;
import 'package:factory_app/name_step.dart' show NameStep;
import 'package:factory_app/ipad/workbench.dart' show Workbench;
import 'package:factory_app/rail.dart' show ClaktoryRail;
import 'package:factory_app/scope.dart' show AppScope;
import 'package:factory_app/sidebar.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'phone_test.dart' show waitFor;

const _orientation = String.fromEnvironment(
  'ORIENTATION',
  defaultValue: 'portrait',
);

/// Whether this run is on an iPad laid out as one (600 points wide or
/// more).
bool onIPad(WidgetTester tester) =>
    deviceCapabilities.idiom == Idiom.pad &&
    !isPhoneLayout(tester.element(find.byType(WidgetsApp).first));

/// Checks the iPad is in the run's orientation (the Simulator turned
/// before the run); nothing on a phone.
Future<void> expectOrientation(WidgetTester tester) async {
  if (deviceCapabilities.idiom != Idiom.pad) return;
  final landscape = _orientation == 'landscape';
  await tester.pump();
  final size = tester.view.physicalSize / tester.view.devicePixelRatio;
  expect(
    size.width > size.height,
    landscape,
    reason:
        'the Simulator is to be turned to $_orientation before the run: '
        '$size',
  );
  // ignore: avoid_print
  print('iPad $_orientation: ${size.width.round()}×${size.height.round()}');
}

/// At Join: the organization's name in its heading, with Sign in with
/// Google under it. Returns the heading. Said: whether it's a dialog over
/// the window (Add a Claktory's) or the window's own page (a first
/// Claktory's pairing screen).
Future<String> atJoinOnIPad(WidgetTester tester) async {
  final heading = find.textContaining(RegExp(r'^Join '));
  await waitFor(tester, heading);
  expect(find.bySemanticsLabel('Sign in with Google'), findsWidgets);
  final text = (heading.evaluate().first.widget as Text).data!;
  // ignore: avoid_print
  print('iPad join: "$text" in ${modalOpen ? 'a dialog' : 'the window'}');
  return text;
}

/// The waiting page, with approval on: "Waiting for Acme to allow this
/// iPad" (the device's own word for itself, whatever it is), the account
/// signed in under it.
Future<void> waitingPage(WidgetTester tester, String org) async {
  await waitFor(
    tester,
    find.textContaining('Waiting for $org to allow this '),
    timeout: const Duration(minutes: 2),
  );
  expect(find.textContaining('Signed in as '), findsOneWidget);
  expect(find.textContaining('Remove from this '), findsOneWidget);
}

/// Signed in: the window holds the organization's identity (the
/// workbench is there from the start on an iPad, so it says nothing).
/// Returns the window's element, for its scope.
Future<Element> signedInOnIPad(WidgetTester tester) async {
  final end = DateTime.now().add(const Duration(minutes: 2));
  while (DateTime.now().isBefore(end)) {
    final shown = find.byType(Workbench).evaluate();
    if (shown.isNotEmpty &&
        AppScope.scope(shown.first).connections.orgs.all.isNotEmpty) {
      return shown.first;
    }
    await tester.pump(const Duration(milliseconds: 250));
  }
  fail("the iPad isn't signed in to the organization after 2 minutes");
}

/// The organization's place in the rail, named "Sales · Acme (host)",
/// opened by its tile; the sidebar shown over the content first where the
/// rail isn't in sight (11" portrait, a Split View half). Then [agent] in
/// the sidebar, opened.
Future<void> openPlaceOnIPad(
  WidgetTester tester,
  String org,
  String agent,
) async {
  final tile = find.descendant(
    of: find.byType(ClaktoryRail),
    matching: find.bySemanticsLabel(RegExp(' · ${RegExp.escape(org)} \\(')),
  );
  final showSidebar = find.bySemanticsLabel('Show sidebar');
  if (showSidebar.evaluate().isNotEmpty) {
    await tester.tap(showSidebar.last);
    await tester.pump(const Duration(milliseconds: 500));
  }
  await waitFor(
    tester,
    tile.hitTestable(),
    timeout: const Duration(minutes: 1),
  );
  final label = tester.getSemantics(tile.first).label;
  // ignore: avoid_print
  print('iPad place: "$label"');
  await tester.tap(tile.hitTestable().first);
  await tester.pump(const Duration(seconds: 1));
  await fillNameStep(tester);
  final row = find
      .descendant(of: find.byType(Sidebar), matching: find.text(agent))
      .hitTestable();
  if (row.evaluate().isEmpty && showSidebar.evaluate().isNotEmpty) {
    await tester.tap(showSidebar.last);
  }
  await waitFor(tester, row, timeout: const Duration(minutes: 1));
  await tester.tap(row.first);
}

/// The organization's Claktory asking the member's name, whenever it
/// does (before its place opens, or over it): answered, so what's under
/// it can be tapped.
Future<void> fillNameStep(WidgetTester tester) async {
  if (find.text("What's your name?").evaluate().isEmpty) return;
  await tester.enterText(
    find
        .descendant(
          of: find.byType(NameStep),
          matching: find.byType(EditableText),
        )
        .last,
    'Ana',
  );
  await tester.pump();
  await tester.tap(
    find.descendant(of: find.byType(NameStep), matching: find.text('Continue')),
  );
  await waitFor(tester, find.text("What's your name?"), gone: true);
}
