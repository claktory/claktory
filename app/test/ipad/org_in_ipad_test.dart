// An iPad let into an organization that gives its person no Claktory yet:
// the organization's faint tile in the rail (beside, or in the sidebar
// over the window where the rail is hidden) opens You're in, whole, in
// "leave" and "this iPad" words, at full width, 11" portrait and a Split
// View half at the largest text. With SHOTS set, PNGs of each:
//   SHOTS=/tmp/in flutter test test/ipad/org_in_ipad_test.dart
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/connections.dart';
import 'package:factory_app/drafts.dart';
import 'package:factory_app/main.dart';
import 'package:factory_app/org/identities.dart';
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/org/join_view.dart' show OrgStep;
import 'package:factory_app/ipad/pair_step.dart' show IPadPairStep;
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/rail.dart' show DeviceDrafts;
import 'package:flutter/rendering.dart' show OffsetLayer;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import '../phone_sizes_test.dart' show loadGeist;
import 'as_ipad.dart';
import 'window_fixtures.dart' show TextFactor;

const _org = 'QUNNRV9PUkdBTklaQVRJT05fS0VZX19fX19fX19fX18';
const _noneYet = 'Acme (acme.claktory.com) · No Claktory yet';

const _studio = RemoteFactory(
  code: 'factory://studio',
  host: '192.168.1.20',
  port: 7420,
  token: 't',
  fingerprint: 'ff',
  name: 'Studio',
  endpointId: 'cccc',
);

OrgIdentity _acme() => OrgIdentity(
  answer: LinkAnswer(
    link: Uri.parse('https://acme.claktory.com'),
    name: 'Acme',
    org: _org,
    enroll: 'e' * 64,
    relays: const ['https://relay.acme.example/'],
  ),
  email: 'ana@acme.com',
  deviceKey: '7' * 64,
  pass: 'the pass',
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

Future<Connections> _show(
  WidgetTester tester,
  Size size,
  double text, {
  required bool studio,
}) async {
  asIPad();
  await tester.runAsync(loadGeist);
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1;
  tester.platformDispatcher.textScaleFactorTestValue = text;
  addTearDown(tester.view.reset);
  addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
  final orgs = OrgIdentities(
    MemoryOrgIdentityStore(),
    reach: (identity) async =>
        const OrgPlaces(serial: 1, person: 'ana@acme.com', places: []),
  );
  await tester.runAsync(() => orgs.keep(_acme()));
  final connections = Connections(
    MemoryConnectionStorage(),
    null,
    null,
    null,
    null,
    orgs,
  )..askStatus = (_) async => null;
  if (studio) connections.add(_studio);
  await tester.pumpWidget(
    FactoryApp(
      drafts: DeviceDrafts(MemoryDraftStorage()),
      connections: connections,
      open: (target) {
        final backend = RecordingBackend(localBackend: false)
          ..connectTo(target);
        if (target == null) return backend;
        backend.workspace.apply(
          Workspace(
            settings: Settings(userName: 'Ana', name: target.name),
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
        return backend;
      },
      localBackend: false,
    ),
  );
  await pumpFrames(tester);
  return connections;
}

/// The card's title and its foot's button both on screen as it opens,
/// without scrolling, at every text size.
void _inSight(WidgetTester tester, Size size) {
  final screen = Offset.zero & size;
  final title = tester.getRect(find.text("You're in Acme"));
  final remove = find.text('Remove from this iPad…');
  expect(screen.contains(title.topLeft), isTrue);
  expect(screen.contains(title.bottomRight), isTrue);
  final at = tester.getRect(remove);
  expect(screen.contains(at.topLeft), isTrue);
  expect(screen.contains(at.bottomRight), isTrue);
  expect(remove.hitTestable(), findsOneWidget);
}

void main() {
  for (final (name, size, text) in [
    ('13-landscape', const Size(1366, 1024), TextFactor.standard),
    ('11-portrait', const Size(834, 1194), TextFactor.standard),
    ('11-portrait-ax5', const Size(834, 1194), TextFactor.ax5),
  ]) {
    testWidgets("$name: with only Acme, You're in takes the first card's "
        "place, and Esc or a tap around it keeps it", (tester) async {
      await _show(tester, size, text, studio: false);
      expect(find.byType(OrgStep), findsOneWidget);
      expect(find.byType(IPadPairStep), findsNothing);
      expect(find.text("You're in Acme"), findsOneWidget);
      expect(find.text('Connect to your Claktory'), findsNothing);
      await _shot(tester, 'org-only-$name');
      expect(tester.takeException(), isNull);
      _inSight(tester, size);

      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await pumpFrames(tester);
      await tester.tapAt(Offset(size.width - 8, size.height - 8));
      await pumpFrames(tester);
      expect(find.text("You're in Acme"), findsOneWidget);
      expect(find.text('Connect to your Claktory'), findsNothing);
      expect(find.byType(IPadPairStep), findsNothing);

      // The rail's + still adds a Claktory, the sidebar shown first where
      // the rail is hidden.
      if (_labeled('Add a Claktory').hitTestable().evaluate().isEmpty) {
        await tester.tap(_labeled('Show sidebar'));
        await pumpFrames(tester);
      }
      await _shot(tester, 'org-only-rail-$name');
      final add = _labeled('Add a Claktory').hitTestable();
      expect(add, findsOneWidget);
      await tester.tap(add);
      await pumpFrames(tester);
      expect(find.text('Add a Claktory'), findsWidgets);
      expect(tester.takeException(), isNull);
      await tester.pumpWidget(const SizedBox());
    });
  }

  for (final (name, size, text) in [
    ('13-landscape', const Size(1366, 1024), TextFactor.standard),
    ('11-portrait', const Size(834, 1194), TextFactor.standard),
    ('split-half-ax5', const Size(678, 1024), TextFactor.ax5),
  ]) {
    testWidgets("$name: the faint tile opens You're in Acme, whole", (
      tester,
    ) async {
      final connections = await _show(tester, size, text, studio: true);
      if (_labeled(_noneYet).hitTestable().evaluate().isEmpty) {
        await tester.tap(_labeled('Show sidebar'));
        await pumpFrames(tester);
      }
      final tile = _labeled(_noneYet).hitTestable();
      expect(tile, findsOneWidget);
      await _shot(tester, 'org-in-rail-$name');
      await tester.tap(tile);
      await pumpFrames(tester);
      await _shot(tester, 'org-in-$name');
      expect(tester.takeException(), isNull);
      expect(find.text("You're in Acme"), findsOneWidget);
      expect(
        find.text(
          'An admin at Acme will give you a Claktory to work in. It opens '
          "here once it's ready. You can leave Claktory meanwhile.",
        ),
        findsOneWidget,
      );
      _inSight(tester, size);
      expect(connections.current?.name, 'Studio');
      await tester.pumpWidget(const SizedBox());
    });
  }
}
