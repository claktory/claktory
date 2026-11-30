// An organization that let this device in but gives its person no
// Claktory yet: a faint tile in the rail and You're in, which shows by
// itself after joining; the organization is asked again every minute, and
// the first Claktory it gives opens by itself, in place of both.
import 'dart:async';

import 'package:factory_app/connections.dart';
import 'package:factory_app/devices.dart' show thisDeviceKind;
import 'package:factory_app/drafts.dart';
import 'package:factory_app/main.dart';
import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/enroll.dart' show Enrollment;
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/org/join_view.dart' show OrgStep, showOrgWaiting;
import 'package:factory_app/org/join_words.dart' show breakingAtDots;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/rail.dart';
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _org = 'QUNNRV9PUkdBTklaQVRJT05fS0VZX19fX19fX19fX18';
const _sales =
    'aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111';
const _acmeAt = 'Acme (acme.claktory.com)';
const _noneYet = '$_acmeAt · No Claktory yet';
const _sales1 = [OrgPlace(endpoint: _sales, name: 'Sales')];

OrgIdentity _acme({bool admitted = true}) => OrgIdentity(
  answer: LinkAnswer(
    link: Uri.parse('https://acme.claktory.com'),
    name: 'Acme',
    org: _org,
    enroll: 'e' * 64,
    relays: const ['https://relay.acme.example/'],
  ),
  email: 'ana@acme.com',
  deviceKey: '7' * 64,
  pass: admitted ? 'the pass' : '',
);

Finder _labeled(String label) => find.byWidgetPredicate(
  (w) => w is Semantics && w.properties.label == label,
);

void main() {
  /// Where Acme lets this device go when asked, and how often it was.
  late List<OrgPlace> signed;
  late int asks;
  late Connections connections;

  Future<OrgPlaces> reach(OrgIdentity identity) async {
    asks++;
    return OrgPlaces(serial: asks, person: 'ana@acme.com', places: signed);
  }

  Future<void> show(
    WidgetTester tester, {
    bool admitted = true,
    bool local = true,
  }) async {
    tester.view.physicalSize = const Size(1200, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    signed = const [];
    asks = 0;
    final orgs = OrgIdentities(MemoryOrgIdentityStore(), reach: reach);
    await tester.runAsync(() => orgs.keep(_acme(admitted: admitted)));
    connections = Connections(
      MemoryConnectionStorage(),
      null,
      null,
      null,
      null,
      orgs,
    );
    await tester.pumpWidget(
      FactoryApp(
        drafts: DeviceDrafts(MemoryDraftStorage()),
        connections: connections,
        open: (target) {
          final backend = RecordingBackend()..connectTo(target);
          backend.workspace.apply(
            Workspace(
              settings: Settings(userName: 'Matt', name: target?.name ?? ''),
            ),
          );
          return backend;
        },
        localBackend: local,
      ),
    );
    await pumpFrames(tester);
  }

  void expectIn() {
    expect(find.text("You're in Acme"), findsOneWidget);
    expect(
      find.text(
        "An admin at Acme will give you a Claktory to work in. It opens here "
        "once it's ready. You can close Claktory meanwhile.",
      ),
      findsOneWidget,
    );
    expect(
      find.text(breakingAtDots('Signed in as ana@acme.com')),
      findsOneWidget,
    );
  }

  testWidgets("let in with no Claktory: the organization's faint tile in "
      "the rail opens You're in", (tester) async {
    await show(tester);
    expect(asks, 1);
    expect(_labeled(_noneYet), findsOneWidget);
    expect(find.text("You're in Acme"), findsNothing);
    final mac = tester.getTopLeft(_labeled('This Mac')).dy;
    expect(tester.getTopLeft(_labeled(_noneYet)).dy, greaterThan(mac));

    await tester.tap(_labeled(_noneYet));
    await pumpFrames(tester);
    expectIn();
    expect(connections.current, isNull, reason: "this Mac's own still shows");
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("just joined, You're in shows by itself; asked again every "
      'minute, the first Claktory Acme gives opens in place of the tile and '
      'the dialog', (tester) async {
    await show(tester);
    connections.orgs.open(connections.orgs.all.single);
    await pumpFrames(tester);
    expectIn();
    connections.orgs.open(connections.orgs.all.single);
    await pumpFrames(tester);
    expect(find.text("You're in Acme"), findsOneWidget, reason: 'one dialog');

    await tester.pump(const Duration(minutes: 1));
    await tester.runAsync(pumpEventQueue);
    await pumpFrames(tester);
    expect(asks, 2);
    expectIn();

    signed = _sales1;
    await tester.pump(const Duration(minutes: 1));
    await tester.runAsync(pumpEventQueue);
    await pumpFrames(tester);
    expect(asks, 3);
    expect(_labeled(_noneYet), findsNothing);
    expect(_labeled('Sales · $_acmeAt'), findsOneWidget);
    expect(connections.current?.name, 'Sales');
    expect(find.text("You're in Acme"), findsNothing);

    await tester.pump(const Duration(minutes: 2));
    expect(asks, 3, reason: 'asked again only while it gives nothing');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("a Claktory given while the dialog is closed opens too", (
    tester,
  ) async {
    await show(tester);
    signed = _sales1;
    await tester.pump(const Duration(minutes: 1));
    await tester.runAsync(pumpEventQueue);
    await pumpFrames(tester);
    expect(connections.current?.name, 'Sales');
    expect(find.text("You're in Acme"), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("the waiting dialog turns into You're in once this Mac is "
      'allowed', (tester) async {
    await show(tester, admitted: false);
    final waiting = '$_acmeAt · Waiting for Acme to allow this $thisDeviceKind';
    expect(_labeled(waiting), findsOneWidget);
    showOrgWaiting(
      tester.element(find.byType(ClaktoryRail)),
      connections.orgs.all.single,
      enrollment: (identities) => Completer<Enrollment>().future,
    ).ignore();
    await pumpFrames(tester);
    expect(
      find.text('Waiting for Acme to allow this $thisDeviceKind'),
      findsOneWidget,
    );

    await tester.runAsync(() => connections.orgs.keep(_acme()));
    await pumpFrames(tester);
    expectIn();
    expect(_labeled(_noneYet), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('Remove from this Mac… takes Acme off it, the dialog and the '
      'tile with it', (tester) async {
    await show(tester);
    await tester.tap(_labeled(_noneYet));
    await pumpFrames(tester);
    await tester.tap(find.text('Remove from this $thisDeviceKind…'));
    await pumpFrames(tester);
    expect(find.text('Remove Acme from this $thisDeviceKind?'), findsOneWidget);
    await tester.tap(find.text('Remove'));
    await tester.runAsync(pumpEventQueue);
    await pumpFrames(tester);
    expect(connections.orgs.all, isEmpty);
    expect(_labeled(_noneYet), findsNothing);
    expect(find.text("You're in Acme"), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("while Acme hasn't said where this Mac may go, it shows "
      'nothing yet', (tester) async {
    tester.view.physicalSize = const Size(1200, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final orgs = OrgIdentities(
      MemoryOrgIdentityStore(),
      reach: (_) async => throw StateError('offline'),
    );
    await tester.runAsync(() => orgs.keep(_acme()));
    await tester.pumpWidget(
      FactoryApp(
        drafts: DeviceDrafts(MemoryDraftStorage()),
        connections: Connections(
          MemoryConnectionStorage(),
          null,
          null,
          null,
          null,
          orgs,
        ),
        open: (target) => RecordingBackend()..connectTo(target),
        localBackend: true,
      ),
    );
    await pumpFrames(tester);
    expect(_labeled(_noneYet), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("a Mac whose only place is Acme: You're in takes Connect to "
      "your Claktory's place, one card that Esc and a click around it "
      "don't close, the tile marked as showing; Acme's first Claktory "
      'then shows in its place', (tester) async {
    await show(tester, local: false);
    connections.orgs.open(connections.orgs.all.single);
    await pumpFrames(tester);
    expectIn();
    expect(find.text('Connect to your Claktory'), findsNothing);
    // On the canvas, as Connect's step: never a scrim over a window of a
    // Claktory this Mac doesn't have.
    final behind = tester.widget<ColoredBox>(
      find
          .descendant(
            of: find.byType(OrgStep),
            matching: find.byType(ColoredBox),
          )
          .first,
    );
    expect(behind.color.a, 1.0);
    final tile = tester.widget<Semantics>(_labeled(_noneYet));
    expect(tile.properties.selected, isTrue);

    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.tapAt(const Offset(1150, 850));
    await pumpFrames(tester);
    expectIn();
    expect(find.text('Connect to your Claktory'), findsNothing);
    await tester.tap(_labeled(_noneYet));
    await pumpFrames(tester);
    expect(find.text("You're in Acme"), findsOneWidget, reason: 'one card');

    signed = _sales1;
    await tester.pump(const Duration(minutes: 1));
    await tester.runAsync(pumpEventQueue);
    await pumpFrames(tester);
    expect(connections.current?.name, 'Sales');
    expect(find.text("You're in Acme"), findsNothing);
    expect(find.text('Connect to your Claktory'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('removed from that Mac, Connect to your Claktory comes back', (
    tester,
  ) async {
    await show(tester, local: false);
    await tester.tap(find.text('Remove from this $thisDeviceKind…'));
    await pumpFrames(tester);
    await tester.tap(find.text('Remove'));
    await tester.runAsync(pumpEventQueue);
    await pumpFrames(tester);
    expect(connections.orgs.all, isEmpty);
    expect(find.text("You're in Acme"), findsNothing);
    expect(find.text('Connect to your Claktory'), findsWidgets);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  for (final local in [false, true]) {
    testWidgets(
      "at the largest text in a short window, You're in's words "
      'scroll above Remove, which stays in sight (${local ? 'the dialog' : 'the card'})',
      (tester) async {
        tester.platformDispatcher.textScaleFactorTestValue = 3.12;
        addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
        await show(tester, local: local);
        tester.view.physicalSize = const Size(900, 560);
        await pumpFrames(tester);
        if (local) {
          await tester.tap(_labeled(_noneYet));
          await pumpFrames(tester);
        }
        // Behind the card, the empty window's own words don't fit a
        // window this short at this size; the card's do.
        tester.takeException();
        final remove = tester.getRect(
          find.text('Remove from this $thisDeviceKind…'),
        );
        expect(remove.top, greaterThanOrEqualTo(0));
        expect(remove.bottom, lessThanOrEqualTo(560));
        final scroll = find.ancestor(
          of: find.text("You're in Acme"),
          matching: find.byType(Scrollable),
        );
        expect(scroll, findsWidgets);
        await tester.drag(scroll.first, const Offset(0, -2000));
        await pumpFrames(tester);
        expect(
          tester.getRect(find.text('Remove from this $thisDeviceKind…')),
          remove,
          reason: 'the button stays where it was as the words scroll',
        );
      },
      variant: TargetPlatformVariant.only(TargetPlatform.macOS),
    );
  }
}
