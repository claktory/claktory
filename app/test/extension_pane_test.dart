// An extension's panel as a pane of the agent's layout: the pane's header
// names it and says how much is left, its body is the panel's alone (no
// title bar or Close of its own), and it shows nothing once the agent no
// longer has the extension on.
import 'package:factory_app/extension_pane.dart';
import 'package:factory_app/pane_chrome.dart' show PaneChrome;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'extensions_test.dart' show checklistView, workspace;
import 'harness.dart';

Future<Harness> _show(WidgetTester tester, Workspace snapshot) async {
  final harness = Harness(snapshot);
  await harness.show(
    tester,
    home: PaneChrome(
      header: (details, controls, {pinned = const []}) =>
          Text('Header: $details'),
      child: Builder(
        builder: (context) => ExtensionPane(
          leaf: ViewLeaf(kind: 'extension', path: 'checklist'),
          agentId: 'a1',
        ),
      ),
    ),
  );
  harness.backend.extensionView.apply(checklistView());
  await settle(tester);
  return harness;
}

Workspace _with({required int left, bool checklist = true}) {
  final snapshot = workspace(checklist: checklist);
  snapshot.agents.firstWhere((agent) => agent.id == 'a1').checklistOpen = left;
  return snapshot;
}

void main() {
  testWidgets("the checklist's pane: its header says how many are left, "
      'over the checklist alone', (tester) async {
    await _show(tester, _with(left: 2));
    expect(find.text('Header: 2 left'), findsOneWidget);
    expect(find.text('Usage circles'), findsOneWidget);
    expect(find.bySemanticsLabel('Close Checklist'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('nothing left: the header says only its name', (tester) async {
    await _show(tester, _with(left: 0));
    expect(find.text('Header: '), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('with the extension off for the agent, nothing shows', (
    tester,
  ) async {
    await _show(tester, _with(left: 2, checklist: false));
    expect(find.textContaining('Header'), findsNothing);
    expect(find.text('Usage circles'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
}
