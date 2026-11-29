// test-bundle: alone (its own test binding records every semantics update)
//
// Windows (and the Mac) read the app through the engine's accessibility
// bridge, which applies each semantics update to a ui::AXTree. The AXTree
// refuses an update that names a node it can't place in the tree, or that
// leaves a node it was told of without its data; the bridge then drops the
// whole update, and later ones that name what it dropped, so Narrator
// keeps reading the screen as it was. This checks every update the app
// sends as the AXTree would.
import 'dart:ui' as ui;

import 'package:factory_app/connections.dart';
import 'package:factory_app/controls.dart' show showModal;
import 'package:factory_app/drafts.dart';
import 'package:factory_app/forms.dart' show FormFrame;
import 'package:factory_app/layout.dart' show leaves;
import 'package:factory_app/main.dart' show FactoryApp;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/rail.dart' show DeviceDrafts;
import 'package:factory_app/settings_view.dart' show SettingRow;
import 'package:factory_app/setup.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show workspace;
import 'device_confirm_test.dart' show FakeAccountApi, signedIn;
import 'harness.dart';
import 'setup_test.dart' show FakeSetupChannel;

/// What the AXTree would say of each update it was sent, in order: empty
/// while every one applies.
final axErrors = <String>[];

/// The tree as the AXTree holds it: each node's children in traversal
/// order.
final _tree = <int, List<int>>{};

class _RecordingBinding extends AutomatedTestWidgetsFlutterBinding {
  @override
  ui.SemanticsUpdateBuilder createSemanticsUpdateBuilder() =>
      _RecordingBuilder(super.createSemanticsUpdateBuilder());
}

class _RecordingBuilder implements ui.SemanticsUpdateBuilder {
  _RecordingBuilder(this._inner);

  final ui.SemanticsUpdateBuilder _inner;
  final _nodes = <int, List<int>>{};

  @override
  dynamic noSuchMethod(Invocation invocation) {
    final named = invocation.namedArguments;
    switch (invocation.memberName) {
      case #updateNode:
        _nodes[named[#id] as int] = List.of(
          named[#childrenInTraversalOrder] as Int32List,
        );
        return Function.apply(_inner.updateNode, const [], named);
      case #updateCustomAction:
        return Function.apply(_inner.updateCustomAction, const [], named);
      case #build:
        _apply(_nodes);
        return _inner.build();
    }
    return super.noSuchMethod(invocation);
  }
}

/// Applies [update] as the engine's bridge does, and records what the
/// AXTree would refuse. The bridge sends it in two: first each moved
/// node's old parent lets go of it, which destroys it and all under it;
/// then the update, in which a moved node and everything under it must
/// come again.
void _apply(Map<int, List<int>> update) {
  Set<int> reach(Map<int, List<int>> tree, Set<int> twice) {
    final reached = <int>{};
    void walk(int id) {
      if (!reached.add(id)) {
        twice.add(id);
        return;
      }
      for (final child in tree[id] ?? const <int>[]) {
        walk(child);
      }
    }

    walk(0);
    return reached;
  }

  final parents = <int, int>{
    for (final MapEntry(key: parent, value: children) in _tree.entries)
      for (final child in children) child: parent,
  };
  final letGo = <int, List<int>>{
    for (final MapEntry(:key, :value) in _tree.entries) key: List.of(value),
  };
  for (final MapEntry(key: id, value: children) in update.entries) {
    for (final child in children) {
      final old = parents[child];
      if (old != null && old != id) letGo[old]?.remove(child);
    }
  }
  final kept = reach(letGo, <int>{});
  final next = <int, List<int>>{
    for (final id in kept) id: ?letGo[id],
    ...update,
  };
  final twice = <int>{};
  final reached = reach(next, twice);
  final problems = [
    for (final id in update.keys)
      if (!reached.contains(id))
        '$id will not be in the tree and is not the new root',
    for (final id in reached)
      if (!next.containsKey(id)) 'Node $id left pending by the update',
    for (final id in twice) 'Node $id has two parents',
  ];
  if (problems.isNotEmpty) {
    axErrors.add(problems.join('; '));
    return;
  }
  _tree
    ..clear()
    ..addAll({for (final id in reached) id: next[id]!});
}

/// The whole app on Windows, as a person has it: this PC's Claktory
/// running, named, past its first steps, with Settings → General beside
/// the conversation ([expanded]: filling the window).
Future<(RecordingBackend, FakeSetupChannel)> _app(
  WidgetTester tester, {
  bool expanded = false,
}) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.windows;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final snapshot = workspace()
    ..settings.name = 'DESKTOP-V07E1OS'
    ..settings.userName = 'Matt'
    ..settings.onboarding = Onboarding(
      model: OnboardingStep.ONBOARDING_STEP_DONE,
      whenAppQuits: OnboardingStep.ONBOARDING_STEP_DONE,
    )
    ..backendService = BackendService(
      state: BackendServiceState.BACKEND_SERVICE_STATE_RUNNING,
      canStop: true,
    );
  late RecordingBackend local;
  final channel = FakeSetupChannel(
    results: {
      'install --check': const InstallResult(
        result: 'already_installed',
        running: true,
      ),
    },
  );
  tester.view.physicalSize = const Size(1400, 900);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    FactoryApp(
      drafts: DeviceDrafts(MemoryDraftStorage()),
      connections: Connections(
        MemoryConnectionStorage(),
        null,
        null,
        null,
        signedIn(FakeAccountApi()),
      ),
      open: (target) {
        local = RecordingBackend(localBackend: true)..connectTo(target);
        local.workspace.apply(snapshot);
        local.connected.value = true;
        return local;
      },
      localBackend: true,
      setupChannel: channel,
    ),
  );
  await pumpFrames(tester);
  expect(_tree.length, greaterThan(10), reason: 'the window is read');

  local.settingsSection.value = 'general';
  await tester.tap(find.text('Settings').last);
  await pumpFrames(tester);
  // The backend takes the layout the app asked for.
  final opened = local.sent.lastWhere((m) => m.hasSetLayout()).setLayout;
  final agent = snapshot.agents.firstWhere((a) => a.id == opened.agentId);
  agent.layout = opened.root;
  if (expanded) {
    agent.layoutFocus = leaves(opened.root).last.id;
  }
  local.workspace.apply(snapshot.deepCopy());
  await pumpFrames(tester);
  expect(
    find.byWidgetPredicate(
      (widget) => widget is SettingRow && widget.label == 'Claktory on this PC',
    ),
    findsOneWidget,
  );
  return (local, channel);
}

void main() {
  _RecordingBinding();

  setUp(() {
    axErrors.clear();
    _tree.clear();
  });

  for (final expanded in [false, true]) {
    testWidgets('turned off from the window\'s menu with Settings '
        '${expanded ? 'filling the window' : 'beside the conversation'}: '
        'the step over the window reaches Narrator', (tester) async {
      final semantics = tester.ensureSemantics();
      final (local, channel) = await _app(tester, expanded: expanded);
      expect(axErrors, isEmpty, reason: 'before');

      local.workspace.apply(
        local.workspace.workspace.deepCopy()..backendService.stopping = true,
      );
      await pumpFrames(tester);
      channel.results['install --check'] = const InstallResult(
        result: 'stopped',
        held: true,
      );
      local.connected.value = false;
      for (var i = 0; i < 40; i++) {
        await tester.pump(const Duration(milliseconds: 250));
      }
      expect(find.text('Claktory is turned off'), findsOneWidget);
      expect(axErrors, isEmpty);
      semantics.dispose();
    });
  }

  testWidgets('a dialog over the window, opened and closed, reaches Narrator', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    await _app(tester);
    showModal(
      tester.element(find.text('Claktory on this PC').first),
      (context, close) => FormFrame(
        title: 'Sign out of Claktory?',
        fields: const [],
        error: null,
        submitLabel: 'Sign out',
        onSubmit: close,
        onCancel: close,
      ),
    );
    await pumpFrames(tester);
    expect(axErrors, isEmpty, reason: 'opened');
    await tester.tap(find.text('Cancel'));
    await pumpFrames(tester);
    expect(axErrors, isEmpty, reason: 'closed');
    semantics.dispose();
  });

  testWidgets('hover cards coming and going reach Narrator', (tester) async {
    final semantics = tester.ensureSemantics();
    await _app(tester);
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    await mouse.addPointer(location: Offset.zero);
    addTearDown(mouse.removePointer);
    for (final y in [60.0, 100.0, 140.0, 180.0, 220.0, 860.0, 880.0]) {
      for (final x in [20.0, 60.0, 120.0, 200.0, 900.0]) {
        await mouse.moveTo(Offset(x, y));
        await tester.pump(const Duration(milliseconds: 600));
      }
    }
    await pumpFrames(tester);
    expect(axErrors, isEmpty);
    semantics.dispose();
  });
}
