// Settings' search lands on the thing a result names: every setting and
// every item it finds has an id, each id an anchor in its section, and
// picking one scrolls to it, marks it whether or not Highlights are on, and
// opens a secret's row. On a Mac ↑/↓ step through the results.
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/settings_search.dart';
import 'package:factory_app/settings_shell.dart';
import 'package:factory_app/settings_view.dart'
    show SettingsView, settingsSectionsOf;
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

final _mac = TargetPlatformVariant.only(TargetPlatform.macOS);

/// A Claktory with something in every section search can name.
Workspace _workspace({List<String> secrets = const ['GITHUB_TOKEN']}) =>
    Workspace(
      settings: Settings(
        userName: 'Matt',
        defaultModel: 'opus',
        notifications: NotificationSettings(),
        checklist: ChecklistSettings(),
      ),
      account: ClaktoryAccount(
        state: ClaktoryAccountState.CLAKTORY_ACCOUNT_STATE_SIGNED_IN,
        email: 'matt@example.com',
      ),
      models: [
        Model(id: 'opus', name: 'Opus', efforts: ['low', 'high']),
      ],
      providers: [
        Provider(
          id: 'anthropic',
          name: 'Claude',
          accounts: [Account(id: 'a1', label: 'Work')],
        ),
      ],
      speechModel: SpeechModel(
        state: SpeechModelState.SPEECH_MODEL_STATE_READY,
        name: 'Parakeet',
      ),
      vault: VaultState(
        exists: true,
        unlocked: true,
        secrets: [
          for (final (i, name) in secrets.indexed)
            SecretInfo(id: 's$i', name: name),
        ],
      ),
      remote: RemoteAccess(
        devices: [PairedDevice(id: 'd1', name: 'Matt’s iPhone')],
      ),
      computers: [Computer(id: 'c1', name: 'Build box')],
      reportTypeRules: ReportTypeRules(fields: 3),
      reportSchemas: [ReportSchema(id: 'r1', name: 'Bug')],
      extensions: [Extension(id: 'browser_control', name: 'Browser control')],
      agentBrowser: AgentBrowser(),
      diagnostics: Diagnostics(),
      deviceActivity: true,
      shortcuts: [Shortcut()],
    );

Future<Harness> _settings(
  WidgetTester tester, {
  Workspace? workspace,
  Size size = const Size(1200, 800),
}) async {
  final harness = Harness(workspace ?? _workspace());
  await harness.show(tester, size: size);
  harness.page.value = AppPage.settings;
  await pumpFrames(tester);
  return harness;
}

List<(_Section, SettingEntry)> _named(WidgetTester tester) {
  final context = tester.element(find.byType(SettingsView).first);
  final workspace = AppScope.of(context).workspace.workspace;
  return [
    for (final section in settingsSectionsOf(context, workspace))
      for (final entry in [...section.entries, ...section.items])
        ((id: section.id, title: section.title), entry),
  ];
}

typedef _Section = ({String id, String title});

Finder get _search =>
    find.byWidgetPredicate((widget) => widget is SettingsSearchField);

Future<void> _type(WidgetTester tester, String words) async {
  await tester.tap(_search);
  await tester.enterText(
    find.descendant(of: _search, matching: find.byType(EditableText)),
    words,
  );
  await pumpFrames(tester);
}

/// The result that reads [label].
Finder _result(String label) => find
    .descendant(of: find.byType(SettingsResultRow), matching: find.text(label))
    .first;

SettingAnchorsState _anchors(WidgetTester tester) =>
    tester.state<SettingAnchorsState>(find.byType(SettingAnchors).last);

void main() {
  test("an item found leads to its own row, not its section's top", () {
    final found = searchSettings(
      [
        const SearchableSection(
          id: 'secrets',
          title: 'Secrets',
          items: [SettingEntry('GITHUB_TOKEN', id: 'secret:GITHUB_TOKEN')],
        ),
      ],
      'github',
      device: 'Mac',
    );
    expect(found.single.section, 'secrets');
    expect(found.single.setting, 'secret:GITHUB_TOKEN');
  });

  testWidgets('every setting and item search finds has an id, and each id '
      'an anchor in its section', (tester) async {
    final harness = await _settings(tester);
    final named = _named(tester);
    expect(named, isNotEmpty);
    final missing = <String>[];
    for (final section in {for (final (section, _) in named) section}) {
      harness.backend.settingsSection.value = section.id;
      await pumpFrames(tester);
      final ids = _anchors(tester).ids.toSet();
      for (final (of, entry) in named) {
        if (of != section) continue;
        if (entry.id.isEmpty) {
          missing.add('${section.title} → ${entry.label}: no id');
        } else if (!ids.contains(entry.id)) {
          missing.add('${section.title} → ${entry.label}: no ${entry.id}');
        }
      }
    }
    expect(missing, isEmpty);
  }, variant: _mac);

  testWidgets('a secret picked from the results is brought into view, '
      'marked with Highlights off, and opened; a click ends the mark', (
    tester,
  ) async {
    final names = [
      for (var i = 0; i < 60; i++) 'KEY_${i.toString().padLeft(2, '0')}',
    ];
    final workspace = _workspace(secrets: names)..highlights = false;
    await _settings(tester, workspace: workspace, size: const Size(1000, 700));
    await _type(tester, 'KEY_30');
    await tester.tap(_result('KEY_30'));
    await pumpFrames(tester);
    await tester.pump(const Duration(milliseconds: 500));
    final anchors = _anchors(tester);
    expect(anchors.marked, 'secret:KEY_30');
    final row = find.byWidgetPredicate(
      (widget) => widget is SettingAnchor && widget.id == 'secret:KEY_30',
    );
    final top = tester.getTopLeft(row).dy;
    expect(top, greaterThanOrEqualTo(0));
    expect(top, lessThan(700 / 2), reason: 'near the top of the page');
    // Its row opened: what uses it is asked for.
    expect(
      find.descendant(of: row, matching: find.textContaining('KEY_30')),
      findsWidgets,
    );

    await tester.tapAt(tester.getCenter(find.byType(SettingAnchors).last));
    await tester.pump();
    expect(anchors.marked, isNull);
  }, variant: _mac);

  testWidgets('the mark goes by itself after a moment', (tester) async {
    await _settings(tester);
    await _type(tester, 'Build box');
    await tester.tap(_result('Build box'));
    await pumpFrames(tester);
    final anchors = _anchors(tester);
    expect(anchors.marked, 'computer:c1');
    await tester.pump(SettingAnchor.markFor + SettingAnchor.fade);
    await tester.pump();
    expect(anchors.marked, isNull);
  }, variant: _mac);

  testWidgets('↓ and ↑ in the search field step through the results, each '
      'shown beside them; Return shows the one picked', (tester) async {
    await _settings(tester);
    await _type(tester, 'build');
    final results = find.byType(SettingsResultRow);
    expect(results.evaluate().length, greaterThan(1));
    bool picked(int i) =>
        tester.widget<SettingsResultRow>(results.at(i)).selected;
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await pumpFrames(tester);
    expect(picked(0), isTrue);
    final first = tester.widget<SettingsResultRow>(results.at(0)).result;
    expect(_anchors(tester).marked, first.setting);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
    await pumpFrames(tester);
    expect(picked(0), isFalse);
    expect(picked(1), isTrue);
    final second = tester.widget<SettingsResultRow>(results.at(1)).result;
    expect(_anchors(tester).marked, second.setting);
    await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
    await pumpFrames(tester);
    expect(picked(0), isTrue);
    expect(find.byType(SettingsResultRow), findsWidgets, reason: 'kept');
  }, variant: _mac);

  testWidgets('on a phone a result opens its page with the keyboard down; '
      'the mark waits for the page to finish sliding in, and Back finds '
      'the results as they were', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    await _settings(tester, size: const Size(390, 844));
    await _type(tester, 'Build box');
    expect(tester.testTextInput.isVisible, isTrue);
    await tester.tap(_result('Build box'));
    await tester.pump();
    await tester.pump();
    expect(tester.testTextInput.isVisible, isFalse);
    await tester.pump(const Duration(milliseconds: 100));
    final anchors = _anchors(tester);
    expect(anchors.marked, isNull, reason: 'still sliding in');
    await pumpFrames(tester);
    await tester.pump(const Duration(milliseconds: 600));
    expect(anchors.marked, 'computer:c1');

    await settle(tester);
    await tester.tap(find.bySemanticsLabel('Back').hitTestable().last);
    await pumpFrames(tester);
    await tester.pump(const Duration(seconds: 1));
    expect(
      find.byType(SettingsResultRow).hitTestable(),
      findsWidgets,
      reason: 'the results, not the section page, are in front',
    );
    expect(
      find.descendant(of: _search, matching: find.text('Build box')),
      findsOneWidget,
    );
  });

  testWidgets('a link into Settings marks the setting the same way', (
    tester,
  ) async {
    final harness = await _settings(
      tester,
      workspace: _workspace()..highlights = false,
    );
    harness.backend.settingsSection.value = settingsPlace('general', 'move');
    await pumpFrames(tester);
    await tester.pump(const Duration(milliseconds: 500));
    expect(_anchors(tester).marked, 'move');
  }, variant: _mac);
}
