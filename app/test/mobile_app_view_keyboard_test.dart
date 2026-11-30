// An app's view on an iPhone with the keyboard up: a field at the foot of
// a view longer than the screen stays above the keyboard once it has focus,
// and so does the Button beside it (under it, at the largest text).
import 'dart:convert';

import 'package:factory_app/app_views/app_view.dart';
import 'package:factory_app/app_views/transport.dart';
import 'package:factory_app/panes.dart' show appKind;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'panes_test.dart' show leaf, row, snapshot, split;
import 'harness.dart';

void main() {
  for (final (name, scale) in [('', 1.0), (' at the largest text', 53 / 17)]) {
    testWidgets(
      'a field and its Button at the foot of a long view stay above the keyboard$name',
      (tester) => _fieldAboveKeyboard(tester, scale),
    );
  }
}

Future<void> _fieldAboveKeyboard(WidgetTester tester, double scale) async {
  tester.platformDispatcher.textScaleFactorTestValue = scale;
  addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final rows = [for (var i = 0; i < 20; i++) 'row$i'];
  final snapshot0 = jsonEncode({
    'version': '1.0',
    'createSurface': {
      'surfaceId': 'org-1',
      'catalogId': appViewCatalogV1,
      'components': [
        {
          'id': 'root',
          'component': 'Column',
          'children': [...rows, 'form', 'notes'],
        },
        for (final row in rows)
          {'id': row, 'component': 'Text', 'text': 'Person $row'},
        {
          'id': 'form',
          'component': 'Row',
          'children': ['email', 'add'],
        },
        {
          'id': 'email',
          'component': 'TextField',
          'label': 'Email',
          'weight': 1,
          'value': {'@path': '/email'},
        },
        {
          'id': 'add',
          'component': 'Button',
          'child': 'add_t',
          'action': {
            'event': {'name': 'add'},
          },
        },
        {'id': 'add_t', 'component': 'Text', 'text': 'Add person'},
        // Built after the form's field: it never gets that field's Button.
        {
          'id': 'notes',
          'component': 'TextField',
          'label': 'Notes',
          'value': {'@path': '/notes'},
        },
      ],
      'dataModel': {'email': '', 'notes': ''},
    },
  });
  final workspace = snapshot(
    layout: split('s1', row, [
      leaf('chat', 'chat'),
      ViewNode(
        id: 'v1',
        leaf: ViewLeaf(
          kind: appKind,
          title: 'People',
          appId: 'org',
          view: 'people',
        ),
      ),
    ]),
  );
  workspace.apps.add(AppInfo(id: 'org', name: 'Org', icon: 'users'));
  final harness = Harness(workspace);
  harness.backend.appSurfaces['org'] = AppSurfaceData(
    surfaceId: 'org-1',
    appId: 'org',
    title: 'People',
    state: AppViewState.open,
    snapshot: snapshot0,
    seq: 0,
    error: '',
  );
  const size = Size(390, 844);
  tester.view.padding = const FakeViewPadding(top: 59, bottom: 34);
  addTearDown(tester.view.resetPadding);
  await harness.show(tester, size: size);
  await pumpFrames(tester);
  await tester.tap(find.bySemanticsLabel(RegExp('^More options for ')));
  await pumpFrames(tester);
  await tester.tap(find.text('Org app · People'));
  await pumpFrames(tester, const Duration(seconds: 1));
  expect(find.byType(AppView), findsOneWidget);
  final field = find.byType(EditableText).first;
  await tester.ensureVisible(field);
  await pumpFrames(tester);
  await tester.tap(field);
  await pumpFrames(tester);
  const keyboard = 336.0;
  tester.view.viewInsets = const FakeViewPadding(bottom: keyboard);
  addTearDown(tester.view.resetViewInsets);
  await pumpFrames(tester, const Duration(seconds: 1));
  final top = size.height - keyboard;
  expect(tester.getRect(field).bottom, lessThanOrEqualTo(top));
  final add = find.widgetWithText(Semantics, 'Add person').first;
  expect(
    tester.getRect(find.text('Add person')).bottom,
    lessThanOrEqualTo(top),
  );
  expect(tester.getRect(add).bottom, lessThanOrEqualTo(top));
  expect(find.text('Add person'), findsOneWidget);
  expect(tester.takeException(), isNull);
}
