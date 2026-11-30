// The catalog's pieces for pages that change who may do what: a Button
// or a menu option that destroys something asks first, in Claktory's own
// words naming the app; a state's tag; a value with the app's copy button.
import 'dart:convert';
import 'dart:math' as math;

import 'package:factory_app/app_views/app_view.dart';
import 'package:factory_app/app_views/tag.dart';
import 'package:factory_app/controls.dart' show TextField, Toggle;
import 'package:factory_app/app_views/transport.dart';
import 'package:factory_app/identity.dart';
import 'package:factory_app/mobile/metrics.dart' show Touch;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart' as pb;
import 'package:factory_app/app_views/choice_row.dart';
import 'package:factory_app/app_views/tab_strip.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart' show RenderParagraph;
import 'package:flutter/services.dart' show LogicalKeyboardKey;

import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_views_test.dart' show FakeAppViewTransport;
import 'harness.dart';
import 'selection_test.dart' show watchClipboard;

Map<String, Object?> _event(String name) => {
  'event': {'name': name},
};

const _removeConfirm = {
  'title': 'Remove Alice?',
  'body': 'She loses access to every Claktory in the organization.',
  'label': 'Remove',
};

/// People: a danger Button that asks, one that doesn't (and so is off),
/// a row's menu with a danger option, a tag and a link to copy.
List<Map<String, Object?>> _people({
  Map<String, Object?>? removeConfirm = _removeConfirm,
}) => [
  {
    'id': 'root',
    'component': 'Column',
    'children': ['remove', 'bare', 'row', 'admin', 'waiting', 'gone', 'link'],
  },
  {
    'id': 'remove',
    'component': 'Button',
    'child': 'remove_t',
    'variant': 'danger',
    'action': _event('remove'),
    'confirm': ?removeConfirm,
  },
  {'id': 'remove_t', 'component': 'Text', 'text': 'Remove Alice…'},
  {
    'id': 'bare',
    'component': 'Button',
    'child': 'bare_t',
    'variant': 'danger',
    'action': _event('bare'),
  },
  {'id': 'bare_t', 'component': 'Text', 'text': 'Revoke now'},
  {
    'id': 'row',
    'component': 'Button',
    'child': 'row_t',
    'menu': {
      'title': 'Alice',
      'options': [
        {
          'label': 'Remove from organization',
          'danger': true,
          'confirm': _removeConfirm,
          'action': _event('remove'),
        },
        {
          'label': 'Revoke without asking',
          'danger': true,
          'action': _event('bare'),
        },
        {'label': 'Make admin', 'action': _event('admin')},
        {'label': 'Rename', 'action': _event('rename')},
      ],
    },
  },
  {'id': 'row_t', 'component': 'Text', 'text': 'Alice'},
  {'id': 'admin', 'component': 'Text', 'text': 'Admin', 'variant': 'tag'},
  {
    'id': 'waiting',
    'component': 'Text',
    'text': 'Waiting for approval',
    'variant': 'tag',
    'tone': 'signal',
  },
  {
    'id': 'gone',
    'component': 'Text',
    'text': 'Revoked',
    'variant': 'tag',
    'tone': 'danger',
  },
  {
    'id': 'link',
    'component': 'Text',
    'text': 'https://claktory.com/join/acme',
    'copy': true,
  },
];

Future<FakeAppViewTransport> _show(
  WidgetTester tester,
  List<Map<String, Object?>> components, {
  Size size = const Size(1200, 900),
  Map<String, Object?> data = const {},
}) async {
  final snapshot = jsonEncode({
    'version': '1.0',
    'createSurface': {
      'surfaceId': 'charts-1',
      'catalogId': appViewCatalogV1,
      'components': components,
      'dataModel': data,
    },
  });
  final transport = FakeAppViewTransport()
    ..answer = (_) => AppSurfaceData(
      surfaceId: 'charts-1',
      appId: 'org',
      title: 'Org',
      state: AppViewState.open,
      snapshot: snapshot,
      seq: 0,
      error: '',
    );
  await Harness(pb.Workspace()).show(
    tester,
    size: size,
    home: AppView(transport: transport, appId: 'org', appName: 'Org'),
  );
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 300));
  return transport;
}

List<String> _sent(FakeAppViewTransport transport) => [
  for (final (_, message) in transport.actions)
    if (message['action'] case {'name': final String name}) name,
];

Color? _color(WidgetTester tester, String text) =>
    tester.widget<Text>(find.text(text).last).style?.color;

void _on(TargetPlatform platform) {
  debugDefaultTargetPlatformOverride = platform;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
}

void main() {
  testWidgets("a danger Button asks first, in Claktory's dialog naming the "
      'app; only Remove sends its action, Cancel nothing', (tester) async {
    _on(TargetPlatform.macOS);
    final transport = await _show(tester, _people());
    final danger = Palette.of(tester.element(find.text('Remove Alice…')))
        .danger;
    expect(_color(tester, 'Remove Alice…'), danger);

    await tester.tap(find.text('Remove Alice…'));
    await tester.pumpAndSettle();
    expect(find.text('Remove Alice?'), findsOneWidget);
    expect(
      find.textContaining('She loses access', findRichText: true),
      findsOneWidget,
    );
    expect(
      find.textContaining('The Org app asks this.', findRichText: true),
      findsOneWidget,
    );
    expect(_sent(transport), isEmpty, reason: 'nothing before an answer');
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(find.text('Remove Alice?'), findsNothing);
    expect(_sent(transport), isEmpty);

    await tester.tap(find.text('Remove Alice…'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Remove'));
    await tester.pumpAndSettle();
    expect(_sent(transport), ['remove']);
  });

  testWidgets('a danger Button without its question is off', (tester) async {
    _on(TargetPlatform.macOS);
    final transport = await _show(tester, _people());
    await tester.tap(find.text('Revoke now'));
    await tester.pumpAndSettle();
    expect(find.text('Cancel'), findsNothing);
    expect(_sent(transport), isEmpty);
  });

  testWidgets("on a phone the question is an action sheet: Remove in "
      "danger's color sends, Cancel doesn't", (tester) async {
    _on(TargetPlatform.iOS);
    final transport = await _show(
      tester,
      _people(),
      size: const Size(390, 844),
    );
    await tester.tap(find.text('Remove Alice…'));
    await tester.pumpAndSettle();
    expect(find.text('Remove Alice?'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(_sent(transport), isEmpty);
    await tester.tap(find.text('Remove Alice…'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Remove'));
    await tester.pumpAndSettle();
    expect(_sent(transport), ['remove']);
  });

  testWidgets("a menu's danger option comes last, after a line, in danger's "
      'color, and asks first; one without its question is left out; the '
      'others send at once', (tester) async {
    _on(TargetPlatform.macOS);
    final transport = await _show(tester, _people());
    await tester.tap(find.text('Alice'));
    await tester.pumpAndSettle();
    final remove = find.text('Remove from organization');
    expect(find.text('Revoke without asking'), findsNothing);
    expect(
      tester.getTopLeft(remove).dy,
      greaterThan(tester.getTopLeft(find.text('Rename')).dy),
      reason: 'last, though the app put it first',
    );
    final danger = Palette.of(tester.element(remove)).danger;
    expect(_color(tester, 'Remove from organization'), danger);
    expect(_color(tester, 'Rename'), isNot(danger));

    await tester.tap(remove);
    await tester.pumpAndSettle();
    expect(find.text('Remove Alice?'), findsOneWidget);
    expect(_sent(transport), isEmpty);
    await tester.tap(find.text('Remove'));
    await tester.pumpAndSettle();
    expect(_sent(transport), ['remove']);

    await tester.tap(find.text('Alice'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Rename'));
    await tester.pumpAndSettle();
    expect(find.text('Cancel'), findsNothing);
    expect(_sent(transport), ['remove', 'rename']);
  });

  testWidgets('an empty title or label is no question: the danger Button '
      'is off', (tester) async {
    _on(TargetPlatform.macOS);
    final transport = await _show(
      tester,
      _people(removeConfirm: {'title': 'Remove Alice?', 'label': ' '}),
    );
    await tester.tap(find.text('Remove Alice…'));
    await tester.pumpAndSettle();
    expect(find.text('Remove Alice?'), findsNothing);
    expect(_sent(transport), isEmpty);
  });

  testWidgets("a tag: its words on one line in its tone's color", (
    tester,
  ) async {
    await _show(tester, _people());
    final palette = Palette.of(tester.element(find.text('Admin')));
    expect(_color(tester, 'Admin'), palette.textMuted);
    expect(_color(tester, 'Waiting for approval'), palette.signal);
    expect(_color(tester, 'Revoked'), palette.danger);
    expect(tester.widget<Text>(find.text('Admin')).maxLines, 1);
    expect(
      tester.getSize(find.byType(AppTag).first).width,
      lessThan(200),
      reason: 'as wide as its words, not the page',
    );
  });

  testWidgets("copy: the app's copy button copies exactly what the text "
      'shows, and sends the app nothing', (tester) async {
    _on(TargetPlatform.macOS);
    final copied = watchClipboard(tester);
    final transport = await _show(tester, _people());
    await tester.tap(find.bySemanticsLabel('Copy'));
    await tester.pump();
    expect(copied, ['https://claktory.com/join/acme']);
    expect(_sent(transport), isEmpty);
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets("a phone's tabs stay on one line and scroll sideways to the "
      'last', (tester) async {
    const titles = ['People', 'Claktories', 'Devices', 'Usage', 'Seats'];
    final tabs = [
      {
        'id': 'root',
        'component': 'Tabs',
        'tabs': [
          for (final (i, title) in titles.indexed)
            {'title': title, 'child': 'page$i'},
        ],
      },
      for (final (i, title) in titles.indexed)
        {'id': 'page$i', 'component': 'Text', 'text': '$title page'},
    ];
    await _show(tester, tabs, size: const Size(390, 844));
    final top = tester.getTopLeft(find.text('People')).dy;
    for (final title in titles) {
      expect(tester.getTopLeft(find.text(title)).dy, top, reason: title);
    }
    await tester.dragUntilVisible(
      find.text('Seats'),
      find.byType(SingleChildScrollView).last,
      const Offset(-100, 0),
    );
    await tester.tap(find.text('Seats'));
    await tester.pump();
    expect(find.text('Seats page'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('Tabs open on the app\'s selected tab, and again whenever the '
      "app changes it; the person's taps choose in between", (tester) async {
    final tabs = [
      {
        'id': 'root',
        'component': 'Tabs',
        'selected': {'@path': '/tab'},
        'tabs': [
          for (final (i, title) in ['People', 'Devices', 'Usage'].indexed)
            {'title': title, 'child': 'page$i'},
        ],
      },
      for (final (i, title) in ['People', 'Devices', 'Usage'].indexed)
        {'id': 'page$i', 'component': 'Text', 'text': '$title page'},
    ];
    final transport = await _show(tester, tabs, data: {'tab': 1});
    expect(find.text('Devices page'), findsOneWidget);
    await tester.tap(find.text('Usage'));
    await tester.pump();
    expect(find.text('Usage page'), findsOneWidget);
    transport.update(1, {
      'updateDataModel': {'path': '/tab', 'value': 0},
    });
    await tester.pump();
    expect(find.text('People page'), findsOneWidget);
  });

  testWidgets('a CheckBox or ChoicePicker with an action sends it once the '
      'person changes it, its context carrying the new value', (tester) async {
    final controls = [
      {
        'id': 'root',
        'component': 'Column',
        'children': ['only', 'piece'],
      },
      {
        'id': 'only',
        'component': 'CheckBox',
        'label': 'Only acme.com accounts',
        'value': {'@path': '/only'},
        'action': {
          'event': {
            'name': 'only',
            'context': {
              'on': {'@path': '/only'},
            },
          },
        },
      },
      {
        'id': 'piece',
        'component': 'ChoicePicker',
        'label': 'Deploy',
        'options': [
          for (final v in ['off', 'read', 'write']) {'label': v, 'value': v},
        ],
        'value': {'@path': '/piece'},
        'action': {
          'event': {
            'name': 'piece',
            'context': {
              'to': {'@path': '/piece'},
            },
          },
        },
      },
    ];
    final transport = await _show(
      tester,
      controls,
      data: {
        'only': false,
        'piece': ['off'],
      },
    );
    await tester.tap(find.byType(Toggle));
    await tester.pump();
    await tester.tap(find.text('write'));
    await tester.pump();
    expect(
      [for (final (_, m) in transport.actions) m['action']],
      [
        containsPair('context', {'on': true}),
        containsPair('context', {
          'to': ['write'],
        }),
      ],
    );
  });

  testWidgets('a ChoicePicker option that asks first: nothing is written or '
      'sent until yes; Cancel leaves the choice as it was', (tester) async {
    _on(TargetPlatform.macOS);
    final picker = [
      {
        'id': 'root',
        'component': 'ChoicePicker',
        'label': 'Rivet may',
        'options': [
          {'label': 'Read People', 'value': 'read'},
          {
            'label': 'Change People',
            'value': 'write',
            'confirm': {'title': 'Let Rivet change People?', 'label': 'Allow'},
          },
        ],
        'value': {'@path': '/rivet'},
        'action': {
          'event': {
            'name': 'rivet',
            'context': {
              'to': {'@path': '/rivet'},
            },
          },
        },
      },
    ];
    final transport = await _show(
      tester,
      picker,
      data: {
        'rivet': ['read'],
      },
    );
    void picked(String label) => expect(
      tester.getSemantics(find.bySemanticsLabel(label)),
      isSemantics(isSelected: true),
      reason: label,
    );
    await tester.tap(find.text('Change People'));
    await tester.pumpAndSettle();
    expect(find.text('Let Rivet change People?'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(transport.actions, isEmpty);
    picked('Read People');
    await tester.tap(find.text('Change People'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Allow'));
    await tester.pumpAndSettle();
    picked('Change People');
    expect(
      transport.actions.single.$2['action'],
      containsPair('context', {
        'to': ['write'],
      }),
    );
    await tester.tap(find.text('Read People'));
    await tester.pumpAndSettle();
    expect(find.text('Cancel'), findsNothing, reason: 'only that option asks');
    expect(transport.actions, hasLength(2));
  });

  testWidgets("a phone's one-of-many past two options is a row with what's "
      'chosen, opening a list with a check by it', (tester) async {
    _on(TargetPlatform.iOS);
    final picker = [
      {
        'id': 'root',
        'component': 'ChoicePicker',
        'label': 'Pipes',
        'options': [
          {'label': 'Off', 'value': 'off'},
          {'label': 'Only within Acme', 'value': 'acme'},
          {'label': 'Anyone', 'value': 'any'},
        ],
        'value': {'@path': '/pipes'},
      },
    ];
    await _show(
      tester,
      picker,
      size: const Size(390, 844),
      data: {
        'pipes': ['acme'],
      },
    );
    expect(find.text('Only within Acme'), findsOneWidget);
    expect(find.text('Off'), findsNothing, reason: 'only in the list');
    await tester.tap(find.text('Pipes'));
    await tester.pumpAndSettle();
    expect(find.text('Off'), findsOneWidget);
    await tester.tap(find.text('Anyone'));
    await tester.pumpAndSettle();
    expect(find.text('Anyone'), findsOneWidget);
    expect(find.text('Off'), findsNothing);
  });

  testWidgets('⌘⇧] and ⌘⇧[ step through the tabs shown, round the ends', (
    tester,
  ) async {
    _on(TargetPlatform.macOS);
    final tabs = [
      {
        'id': 'root',
        'component': 'Tabs',
        'tabs': [
          for (final (i, title) in ['People', 'Devices', 'Usage'].indexed)
            {'title': title, 'child': 'page$i'},
        ],
      },
      for (final (i, title) in ['People', 'Devices', 'Usage'].indexed)
        {'id': 'page$i', 'component': 'Text', 'text': '$title page'},
    ];
    await _show(tester, tabs);
    Future<void> press(LogicalKeyboardKey bracket) async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(bracket);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await tester.pump();
    }

    expect(AppTabsKeys.available.value, isTrue);
    await press(LogicalKeyboardKey.bracketRight);
    expect(find.text('Devices page'), findsOneWidget);
    await press(LogicalKeyboardKey.bracketLeft);
    await press(LogicalKeyboardKey.bracketLeft);
    expect(find.text('Usage page'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    expect(AppTabsKeys.available.value, isFalse, reason: 'gone with them');
  });

  testWidgets("tabs that don't fit: the chosen one is scrolled into sight", (
    tester,
  ) async {
    final titles = [for (var i = 0; i < 8; i++) 'Section number $i'];
    final tabs = [
      {
        'id': 'root',
        'component': 'Tabs',
        'selected': 7,
        'tabs': [
          for (final (i, title) in titles.indexed)
            {'title': title, 'child': 'page$i'},
        ],
      },
      for (final (i, _) in titles.indexed)
        {'id': 'page$i', 'component': 'Text', 'text': 'page $i'},
    ];
    await _show(tester, tabs, size: const Size(390, 844));
    await tester.pumpAndSettle();
    final last = tester.getRect(find.text('Section number 7'));
    expect(last.left, greaterThanOrEqualTo(0));
    expect(last.right, lessThanOrEqualTo(390));
  });

  testWidgets('a field and its Button at a large text size: one under the '
      'other, the Button as wide as the field', (tester) async {
    final form = [
      {
        'id': 'root',
        'component': 'Row',
        'children': ['email', 'add'],
      },
      {
        'id': 'email',
        'component': 'TextField',
        'label': 'Email',
        'value': {'@path': '/email'},
      },
      {
        'id': 'add',
        'component': 'Button',
        'child': 'add_t',
        'action': _event('add'),
      },
      {'id': 'add_t', 'component': 'Text', 'text': 'Add person'},
    ];
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await _show(tester, form, size: const Size(390, 844), data: {'email': ''});
    final field = tester.getRect(find.byType(EditableText));
    final button = tester.getRect(
      find
          .ancestor(
            of: find.text('Add person'),
            matching: find.byType(SizedBox),
          )
          .first,
    );
    expect(button.top, greaterThan(field.bottom));
    expect(button.width, greaterThan(300));
  });

  testWidgets('a list row at a large text size: its tag and ⋯ beside the '
      "words while they fit, under them when they don't, never breaking a "
      'word', (tester) async {
    // The tag after the words, or beside the name in them.
    List<Map<String, Object?>> person(
      String name,
      String email, {
      required bool tagByName,
    }) => [
      {
        'id': 'root',
        'component': 'Row',
        'children': tagByName ? ['who', 'more'] : ['who', 'role', 'more'],
      },
      {
        'id': 'who',
        'component': 'Column',
        'weight': 1,
        'children': [tagByName ? 'head' : 'name', 'email'],
      },
      {
        'id': 'head',
        'component': 'Row',
        'children': ['name', 'role'],
      },
      {'id': 'name', 'component': 'Text', 'text': name},
      {'id': 'email', 'component': 'Text', 'text': email, 'variant': 'caption'},
      {'id': 'role', 'component': 'Text', 'text': 'Admin', 'variant': 'tag'},
      {
        'id': 'more',
        'component': 'Button',
        'child': 'more_t',
        'action': _event('more'),
      },
      {'id': 'more_t', 'component': 'Text', 'text': '⋯'},
    ];
    tester.platformDispatcher.textScaleFactorTestValue = 2.35;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);

    for (final tagByName in [false, true]) {
      await tester.pumpWidget(const SizedBox());
      await _show(
        tester,
        person(
          'Margarida Albuquerque-Duarte',
          'mg@acme.com',
          tagByName: tagByName,
        ),
        size: const Size(507, 900),
      );
      final email = find.text('mg@acme.com');
      expect(
        tester.getRect(find.text('⋯')).top,
        greaterThan(tester.getRect(email).bottom),
      );
      final paragraph = tester.renderObject<RenderParagraph>(
        find.descendant(of: email, matching: find.byType(RichText)),
      );
      expect(
        paragraph.getMaxIntrinsicWidth(double.infinity),
        lessThanOrEqualTo(tester.getSize(email).width + 0.5),
        reason: 'the email is on one line',
      );

      await tester.pumpWidget(const SizedBox());
      await _show(
        tester,
        person('Bo', 'bo@acme.com', tagByName: tagByName),
        size: const Size(834, 900),
      );
      final shortEmail = tester.getRect(find.text('bo@acme.com'));
      expect(
        tester.getRect(find.text('Admin')).left,
        greaterThan(tester.getRect(find.text('Bo')).right),
      );
      expect(tester.getRect(find.text('⋯')).top, lessThan(shortEmail.bottom));
    }
  });

  testWidgets("a list's rows: the ⋯ lined up at the trailing edge, level "
      "with the name; a line between rows; a tag, option or ⋯ bound to \"\" "
      'left out', (tester) async {
    _on(TargetPlatform.macOS);
    final people = [
      {
        'id': 'root',
        'component': 'List',
        'children': {'componentId': 'row', 'path': '/people'},
      },
      {
        'id': 'row',
        'component': 'Row',
        'children': ['who', 'more'],
      },
      {
        'id': 'who',
        'component': 'Column',
        'children': ['head', 'email'],
      },
      {
        'id': 'head',
        'component': 'Row',
        'children': ['name', 'role'],
      },
      {
        'id': 'name',
        'component': 'Text',
        'text': {'@path': 'name'},
      },
      {
        'id': 'email',
        'component': 'Text',
        'variant': 'caption',
        'text': {'@path': 'email'},
      },
      {
        'id': 'role',
        'component': 'Text',
        'variant': 'tag',
        'text': {'@path': 'tag'},
      },
      {
        'id': 'more',
        'component': 'Button',
        'child': 'more_t',
        'menu': {
          'options': [
            {
              'label': {'@path': 'demote'},
              'action': _event('demote'),
            },
            {
              'label': {'@path': 'remove'},
              'action': _event('remove'),
            },
          ],
        },
      },
      {'id': 'more_t', 'component': 'Text', 'text': '⋯'},
    ];
    await _show(
      tester,
      people,
      data: {
        'people': [
          {
            'name': 'Ana Duarte',
            'email': 'ana@acme.com',
            'tag': 'Admin',
            'demote': 'Remove as admin',
            'remove': 'Remove…',
          },
          {
            'name': 'Bo Lindqvist-Moreau',
            'email': 'bo@acme.com',
            'tag': '',
            'demote': '',
            'remove': 'Remove…',
          },
          {
            'name': 'Cy',
            'email': 'cy@acme.com',
            'tag': ' ',
            'demote': '',
            'remove': '',
          },
        ],
      },
    );
    expect(find.byType(AppTag), findsOneWidget);
    final more = find.text('⋯');
    expect(more, findsNWidgets(2));
    final ana = tester.getRect(more.at(0));
    final bo = tester.getRect(more.at(1));
    expect(ana.right, moreOrLessEquals(bo.right));
    expect(ana.right, greaterThan(1000));
    final name = tester.getRect(find.text('Ana Duarte'));
    expect(ana.center.dy, inInclusiveRange(name.top, name.bottom));
    expect(
      tester.getRect(find.text('Admin')).left,
      lessThan(name.right + Space.l),
    );
    final within = tester.getRect(find.text('ana@acme.com')).top - name.bottom;
    final between =
        tester.getRect(find.text('Bo Lindqvist-Moreau')).top -
        tester.getRect(find.text('ana@acme.com')).bottom;
    expect(between, greaterThan(within + Space.s));

    await tester.tap(more.at(1));
    await tester.pumpAndSettle();
    expect(find.text('Remove…'), findsWidgets);
    expect(find.text('Remove as admin'), findsNothing);
  });

  testWidgets("on touch a list's rows are each as tall as a finger needs", (
    tester,
  ) async {
    _on(TargetPlatform.iOS);
    await _show(
      tester,
      [
        {
          'id': 'root',
          'component': 'List',
          'children': {'componentId': 'item', 'path': '/items'},
        },
        {
          'id': 'item',
          'component': 'Text',
          'text': {'@path': 'name'},
        },
      ],
      size: const Size(390, 844),
      data: {
        'items': [
          {'name': 'One'},
          {'name': 'Two'},
        ],
      },
    );
    expect(
      tester.getRect(find.text('Two')).top -
          tester.getRect(find.text('One')).top,
      greaterThanOrEqualTo(Touch.row + 1),
    );
  });

  List<Map<String, Object?>> addForm() => [
    {
      'id': 'root',
      'component': 'Row',
      'children': ['email', 'add'],
    },
    {
      'id': 'email',
      'component': 'TextField',
      'label': 'Email',
      'value': {'@path': '/email'},
    },
    {
      'id': 'add',
      'component': 'Button',
      'child': 'add_t',
      'action': _event('add'),
    },
    {'id': 'add_t', 'component': 'Text', 'text': 'Add person'},
  ];

  testWidgets("a field's Button sits beside its box, centred on it, the "
      "field's note under both", (tester) async {
    _on(TargetPlatform.macOS);
    await _show(tester, addForm(), data: {'email': ''});
    final box = tester.getRect(find.byType(TextField));
    final button = tester.getRect(find.text('Add person'));
    expect(button.center.dy, moreOrLessEquals(box.center.dy, epsilon: 1));
    expect(button.left, greaterThan(box.right));
    final note = tester.getRect(find.text('Org gets what you type here.'));
    expect(note.top, greaterThanOrEqualTo(box.bottom));
  });

  testWidgets('on a phone, typing in a field keeps its note and the Button '
      'under it in sight above the keyboard', (tester) async {
    _on(TargetPlatform.iOS);
    for (final scale in [1.0, 2.0]) {
      tester.platformDispatcher.textScaleFactorTestValue = scale;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await tester.pumpWidget(const SizedBox());
      await _show(
        tester,
        addForm(),
        size: const Size(390, 844),
        data: {'email': ''},
      );
      final field = tester.widget<TextField>(find.byType(TextField));
      final box = tester.getRect(find.byType(TextField));
      final last = [
        tester.getRect(find.text('Add person')).bottom,
        tester.getRect(find.text('Org gets what you type here.')).bottom,
      ].reduce(math.max);
      expect(
        field.scrollPadding.bottom,
        greaterThanOrEqualTo(last - box.bottom + Space.s),
        reason: 'at ${scale}x',
      );
    }
  });

  testWidgets('copy on a touch screen also offers the share sheet', (
    tester,
  ) async {
    _on(TargetPlatform.iOS);
    await _show(tester, _people(), size: const Size(390, 844));
    expect(find.text('Share link…'), findsOneWidget);
  });

  testWidgets("a phone's two chips too wide for one line: the same row; two "
      'that fit stay chips', (tester) async {
    _on(TargetPlatform.iOS);
    List<Map<String, Object?>> picker(String a, String b) => [
      {
        'id': 'root',
        'component': 'ChoicePicker',
        'label': 'Who can join',
        'displayStyle': 'chips',
        'options': [
          {'label': a, 'value': 'a'},
          {'label': b, 'value': 'b'},
        ],
        'value': {'@path': '/who'},
      },
    ];
    await _show(
      tester,
      picker(
        'Only people in Acme who were invited',
        'Anyone with the link, inside or outside',
      ),
      size: const Size(390, 844),
      data: {
        'who': ['a'],
      },
    );
    expect(find.byType(ChoiceRow), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await _show(
      tester,
      picker('Acme', 'Anyone'),
      size: const Size(390, 844),
      data: {
        'who': ['a'],
      },
    );
    expect(find.byType(ChoiceRow), findsNothing);
    expect(find.text('Anyone'), findsOneWidget);
  });
}
