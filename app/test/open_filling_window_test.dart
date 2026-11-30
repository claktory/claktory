import 'package:factory_app/controls.dart';
import 'package:factory_app/open_filling_window.dart' show leafFillsWindow;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/settings_view.dart' show settingsSectionsOf;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace([Map<String, bool> chosen = const {}]) => Workspace(
  agents: [Agent(id: 'rivet', name: 'Rivet', modelAvailable: true)],
  selectedAgentId: 'rivet',
  settings: Settings(userName: 'Matt', openFillingWindow: chosen.entries),
  apps: [
    AppInfo(
      id: 'charts',
      name: 'Charts',
      views: [AppViewSpec(id: 'main', title: 'Charts')],
    ),
    AppInfo(id: 'telegram', name: 'Telegram'),
  ],
  appsAvailable: true,
);

Future<void> _openDisplay(
  WidgetTester tester,
  Harness harness, {
  Size size = const Size(1200, 900),
}) async {
  await harness.show(tester, size: size);
  harness.page.value = AppPage.settings;
  await settle(tester);
  await revealInSettings(tester, find.text('How windows open'));
  await settle(tester);
}

Finder _row(String kind) => find.byKey(ValueKey('open-filling-$kind'));

Select<bool> _select(WidgetTester tester, String kind) => tester.widget(
  find.descendant(of: _row(kind), matching: find.byType(Select<bool>)),
);

Map<String, bool> _sent(Harness harness) => {
  for (final entry
      in harness.last.updateSettings.openFillingWindow.kinds.entries)
    entry.key: entry.value,
};

void main() {
  testWidgets('each kind shows how it opens: apps fill the window, the '
      'rest open beside the conversation, until changed', (tester) async {
    final harness = Harness(_workspace({'map': true}));
    await _openDisplay(tester, harness);
    expect(_select(tester, 'text').value, isFalse);
    expect(_select(tester, 'app').value, isTrue);
    expect(_select(tester, 'map').value, isTrue);
    // Its default says so.
    expect(_select(tester, 'text').options.map((option) => option.label), [
      'Beside the conversation (default)',
      'Fill the window',
    ]);
    expect(_select(tester, 'app').options.map((option) => option.label), [
      'Beside the conversation',
      'Fill the window (default)',
    ]);
    // An app with views has a row of its own under Apps, following it
    // until set; one with none opens nothing to fill.
    expect(_select(tester, 'app:charts').value, isTrue);
    expect(_row('app:telegram'), findsNothing);
    expect(find.text('Restore defaults'), findsOneWidget);
  });

  testWidgets('a choice sends the whole map; its default takes the kind out', (
    tester,
  ) async {
    final harness = Harness(_workspace({'map': true}));
    await _openDisplay(tester, harness);

    _select(tester, 'pdf').onChanged(true);
    await settle(tester);
    expect(_sent(harness), {'map': true, 'pdf': true});

    _select(tester, 'map').onChanged(false);
    await settle(tester);
    expect(_sent(harness), isEmpty);

    // One app beside the conversation while apps fill the window.
    _select(tester, 'app:charts').onChanged(false);
    await settle(tester);
    expect(_sent(harness), {'map': true, 'app:charts': false});

    await tester.ensureVisible(find.text('Restore defaults'));
    await settle(tester);
    await tester.tap(find.text('Restore defaults'));
    await settle(tester);
    expect(harness.last.hasUpdateSettings(), isTrue);
    expect(_sent(harness), isEmpty);
  });

  testWidgets('sound files have a row of their own, beside the conversation '
      'until chosen to fill the window, and then an audio pane fills it', (
    tester,
  ) async {
    final harness = Harness(_workspace());
    await _openDisplay(tester, harness);
    expect(
      find.descendant(of: _row('audio'), matching: find.text('Sound files')),
      findsOneWidget,
    );
    expect(_select(tester, 'audio').value, isFalse);
    _select(tester, 'audio').onChanged(true);
    await settle(tester);
    expect(_sent(harness), {'audio': true});
    final chosen = Settings(openFillingWindow: {'audio': true}.entries);
    final song = ViewLeaf(kind: 'audio', path: '/w/song.m4a');
    expect(leafFillsWindow(chosen, song), isTrue);
    expect(leafFillsWindow(Settings(), song), isFalse);
  });

  testWidgets('it shows what the backend keeps, not what was picked', (
    tester,
  ) async {
    final harness = Harness(_workspace());
    await _openDisplay(tester, harness);
    expect(find.text('Restore defaults'), findsNothing);
    _select(tester, 'usage').onChanged(true);
    await settle(tester);
    expect(_select(tester, 'usage').value, isFalse);
    await harness.apply(tester, _workspace({'usage': true}));
    expect(_select(tester, 'usage').value, isTrue);
    expect(find.text('Restore defaults'), findsOneWidget);
  });

  testWidgets('a phone fills its screen with everything: no rows', (
    tester,
  ) async {
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(390, 844));
    final context = tester.element(find.byType(Overlay).first);
    final entries = [
      for (final section in settingsSectionsOf(context, _workspace()))
        for (final entry in section.entries) entry.id,
    ];
    expect(entries, contains('panes'));
    expect(entries, isNot(contains('open-filling')));
  });
}
