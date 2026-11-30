// An agent's panels are panes of its layout: the header's buttons and ⋯
// open one right of the conversation, the next under it, close one in
// sight, and bring one out of sight back into view; viewers give way
// before panels; a window too narrow for one beside the conversation
// shows it in the conversation's place; an older Claktory keeps its column.
import 'package:factory_app/layout.dart' hide find;
import 'package:factory_app/panes.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'extensions_test.dart' show checklistView, workspace;
import 'harness.dart';
import 'tasks_test.dart' show tasksView;

ViewNode _leaf(String id, String kind, [String path = '']) => ViewNode(
  id: id,
  leaf: ViewLeaf(kind: kind, path: path),
);

ViewNode _row(List<ViewNode> children, [List<double> weights = const []]) =>
    ViewNode(
      id: 'row',
      split: ViewSplit(
        axis: ViewAxis.VIEW_AXIS_ROW,
        children: children,
        weights: weights,
      ),
    );

List<String> _kinds(ViewNode root) => [
  for (final leaf in leaves(root))
    leaf.leaf.path.isEmpty ? leaf.leaf.kind : leaf.leaf.path,
];

Workspace _withLayout(ViewNode? root, {String focus = '', String? version}) {
  final snapshot = workspace();
  final agent = snapshot.agents.firstWhere((agent) => agent.id == 'a1');
  if (root != null) agent.layout = root;
  agent.layoutFocus = focus;
  if (version != null) snapshot.version = version;
  return snapshot;
}

Future<Harness> _show(
  WidgetTester tester,
  Workspace snapshot, {
  Size size = const Size(1400, 900),
}) async {
  final harness = Harness(snapshot)..backend.appliesLayouts = true;
  await harness.show(tester, size: size);
  await settle(tester);
  return harness;
}

Future<void> _tapChecklist(WidgetTester tester) async {
  await tester.tap(find.byKey(const ValueKey('panel-button:checklist')));
  await settle(tester);
}

void main() {
  test('the first panel opens right of the conversation with a third of '
      'its room, the next under it, so the conversation keeps its room', () {
    final first = withExtension(chatOnly(), 'checklist');
    expect(_kinds(first.root), ['chat', 'checklist']);
    expect(sharesOf(first.root.split)[1], closeTo(1 / 3, 1e-9));
    final second = withExtension(first.root, 'agents');
    expect(_kinds(second.root), ['chat', 'checklist', 'agents']);
    expect(second.root.split.children, hasLength(2));
    expect(sharesOf(second.root.split)[0], closeTo(2 / 3, 1e-9));
    final column = second.root.split.children[1];
    expect(column.split.axis, ViewAxis.VIEW_AXIS_COLUMN);
    expect(
      leaves(second.root)
          .firstWhere((leaf) => leaf.id == second.paneId)
          .leaf
          .path,
      'agents',
    );
  });

  test('to make room a viewer gives way before a panel', () {
    final root = _row([
      _leaf('chat', chatKind),
      _leaf('panel', extensionKind, 'checklist'),
      _leaf('file', 'text', '/notes.md'),
    ]);
    // Room for the conversation, Settings and one pane of 280 beside them.
    final placed = withPage(
      root,
      AppPage.settings,
      fit: (room: 360 + 1 + 320 + 1 + 280.0, chatLeast: 360),
    );
    expect(_kinds(placed), ['chat', 'settings', 'checklist']);
    expect(givingWay(root)?.id, 'file');
    expect(
      givingWay(_row([_leaf('chat', chatKind), root.split.children[1]]))?.id,
      'panel',
    );
  });

  test('a file opened beside a panel goes right of the conversation, '
      "never into the panels' column", () {
    final root = _row([
      _leaf('chat', chatKind),
      _leaf('panel', extensionKind, 'checklist'),
    ]);
    expect(_kinds(open(root, '/notes.md').root), [
      'chat',
      '/notes.md',
      'checklist',
    ]);
  });

  testWidgets("the header's Checklist opens its pane, and closes it while "
      "it's in sight", (tester) async {
    final harness = await _show(tester, _withLayout(null));
    await _tapChecklist(tester);
    final opened = harness.last.setLayout;
    expect(_kinds(opened.root), ['chat', 'checklist']);
    expect(opened.hasFocus(), isFalse);
    await _tapChecklist(tester);
    expect(harness.last.setLayout.hasRoot(), isFalse);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('with another pane expanded over it, its panel is brought back '
      'into view instead of closed', (tester) async {
    final root = _row([
      _leaf('chat', chatKind),
      _leaf('panel', extensionKind, 'checklist'),
      _leaf('file', 'text', '/notes.md'),
    ]);
    final harness = await _show(tester, _withLayout(root, focus: 'file'));
    togglePanel(
      harness.backend,
      harness.backend.workspace.agent('a1')!,
      'checklist',
    );
    await settle(tester);
    final sent = harness.last.setLayout;
    expect(sent.focus, '');
    expect(_kinds(sent.root), ['chat', 'checklist', '/notes.md']);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets("in a window too narrow for it beside the conversation, it "
      "takes the conversation's place", (tester) async {
    final harness = await _show(
      tester,
      _withLayout(null),
      size: const Size(820, 900),
    );
    await _tapChecklist(tester);
    final sent = harness.last.setLayout;
    final pane = leaves(sent.root)
        .firstWhere((leaf) => leaf.leaf.kind == extensionKind);
    expect(sent.focus, pane.id);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('back from it there, it closes rather than squeezing in '
      'beside the conversation', (tester) async {
    final harness = await _show(
      tester,
      _withLayout(null),
      size: const Size(820, 900),
    );
    await _tapChecklist(tester);
    expect(harness.last.setLayout.focus, isNotEmpty);
    await tester.tap(find.text('Back to Builder'));
    await settle(tester);
    final sent = harness.last.setLayout;
    expect(sent.focus, '');
    expect(sent.hasRoot(), isFalse);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('two panels open at once each show what the backend sent for '
      'it', (tester) async {
    final first = withExtension(chatOnly(), 'checklist');
    final snapshot = _withLayout(withExtension(first.root, 'tasks').root);
    snapshot.extensions.add(
      Extension(id: 'tasks', name: 'Tasks', icon: 'terminal'),
    );
    snapshot.agents
        .firstWhere((agent) => agent.id == 'a1')
        .extensions
        .add(AgentExtension(id: 'tasks', enabled: true));
    final harness = await _show(tester, snapshot);
    harness.backend.extensionView.apply(checklistView());
    harness.backend.extensionView.apply(tasksView([]));
    await settle(tester);
    expect(find.text('Usage circles'), findsOneWidget);
    expect(find.text('No background tasks in the last day.'), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('an older Claktory opens its column, as before', (tester) async {
    final harness = await _show(tester, _withLayout(null, version: 'v0.1.32'));
    await _tapChecklist(tester);
    expect(harness.last.openPanel.extensionId, 'checklist');
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));
}
