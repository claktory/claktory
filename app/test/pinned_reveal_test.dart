// A pin's double click on a computer: the pinned agent's row in the tree
// below comes into view, its project and lead opened if folded, scrolled
// to (at once with Reduce Motion) and glowing once. The first click opens
// the agent as a single click does; the second doesn't open it again.
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/sidebar.dart' show Sidebar;
import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Agent _agent(
  String id,
  String name, {
  required String project,
  String lead = '',
  bool collapsed = false,
}) => Agent(
  id: id,
  name: name,
  projectId: project,
  leadId: lead,
  parentId: lead,
  collapsed: collapsed,
  modelAvailable: true,
);

/// Twelve projects of five agents each above "Last", folded, where June
/// reports to Lead, folded too ([leadOpen] apart from the project, as the
/// Claktory's answers can come), after [bakers] more of Last's agents;
/// June is pinned.
Workspace _workspace({bool open = false, bool? leadOpen, int bakers = 0}) =>
    Workspace(
      projects: [
        for (var p = 0; p < 12; p++) Project(id: 'p$p', name: 'Project $p'),
        Project(id: 'last', name: 'Last', collapsed: !open),
      ],
      agents: [
        for (var p = 0; p < 12; p++)
          for (var a = 0; a < 5; a++)
            _agent('a$p-$a', 'Agent $p-$a', project: 'p$p'),
        for (var b = 0; b < bakers; b++)
          _agent('baker$b', 'Baker $b', project: 'last'),
        _agent('lead', 'Lead', project: 'last', collapsed: !(leadOpen ?? open)),
        _agent('june', 'June', project: 'last', lead: 'lead'),
      ],
      settings: Settings(pinnedAgents: ['june']),
      highlights: true,
    );

/// June's rows in the sidebar: her pin, then her row in the tree.
final _june = find.descendant(
  of: find.byType(Sidebar),
  matching: find.text('June'),
);
final _pin = _june.first;

Future<void> _click(WidgetTester tester) =>
    tester.tap(_pin, kind: PointerDeviceKind.mouse);

void main() {
  for (final still in [false, true]) {
    testWidgets('a double click on a pin opens its project and lead and '
        'brings its row in the tree into view${still ? ', at once with '
                  'Reduce Motion' : ''}', (tester) async {
      final harness = Harness(_workspace());
      await harness.show(tester, size: const Size(1200, 700));
      tester.platformDispatcher.accessibilityFeaturesTestValue =
          FakeAccessibilityFeatures(disableAnimations: still);
      addTearDown(
        tester.platformDispatcher.clearAccessibilityFeaturesTestValue,
      );
      await settle(tester);
      expect(_june, findsOneWidget);

      await _click(tester);
      await tester.pump(const Duration(milliseconds: 80));
      await _click(tester);
      await tester.pump();
      // Opened once, by the first click.
      expect(harness.backend.sent.where((m) => m.hasSelectAgent()).length, 1);
      expect(
        harness.backend.sent
            .where((m) => m.hasSetProjectCollapsed())
            .single
            .setProjectCollapsed,
        SetProjectCollapsed(projectId: 'last', collapsed: false),
      );
      expect(
        harness.backend.sent
            .where((m) => m.hasSetAgentCollapsed())
            .single
            .setAgentCollapsed,
        SetAgentCollapsed(agentId: 'lead', collapsed: false),
      );

      await harness.apply(
        tester,
        _workspace(open: true)..selectedAgentId = 'june',
      );
      final list = tester
          .state<ScrollableState>(
            find
                .ancestor(
                  of: find.text('Project 0'),
                  matching: find.byType(Scrollable),
                )
                .first,
          )
          .position;
      final offsets = <double>{};
      final glowing = <String>{};
      for (var frame = 0; frame < 90; frame++) {
        await tester.pump(const Duration(milliseconds: 16));
        offsets.add(list.pixels);
        glowing.add(
          [for (final glow in harness.backend.highlights.glows) glow.key]
              .join(' '),
        );
      }
      // With Reduce Motion, the list jumps: from where it was to where the
      // row shows, nothing between. Else it scrolls there.
      expect(offsets.length, still ? 2 : greaterThan(3));
      expect(_june, findsNWidgets(2));
      final row = _june.last;
      expect(row.hitTestable(), findsOneWidget);
      // Glowing once, the pin not with it.
      expect(glowing, {'', 'tree:june'});
      await tester.pump(const Duration(seconds: 2));
    });
  }

  testWidgets('its project and its lead opening apart, the lead after the '
      'project has finished growing: it scrolls only once the lead is open, '
      'its row whole in view', (tester) async {
    final harness = Harness(_workspace(bakers: 18));
    await harness.show(tester, size: const Size(1200, 700));
    await settle(tester);
    final list = tester
        .state<ScrollableState>(
          find
              .ancestor(
                of: find.text('Project 0'),
                matching: find.byType(Scrollable),
              )
              .first,
        )
        .position;
    list.jumpTo(list.maxScrollExtent);
    await settle(tester);

    await _click(tester);
    await tester.pump(const Duration(milliseconds: 80));
    await _click(tester);
    await tester.pump();
    await harness.apply(
      tester,
      _workspace(open: true, leadOpen: false, bakers: 18)
        ..selectedAgentId = 'june',
    );
    for (var frame = 0; frame < 40; frame++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    expect(harness.backend.highlights.glows, isEmpty);
    await harness.apply(
      tester,
      _workspace(open: true, bakers: 18)..selectedAgentId = 'june',
    );
    for (var frame = 0; frame < 90; frame++) {
      await tester.pump(const Duration(milliseconds: 16));
    }
    final row = _june.last;
    expect(row.hitTestable(), findsOneWidget);
    final viewport = tester.getRect(
      find.ancestor(of: row, matching: find.byType(Scrollable)).first,
    );
    // Whole, in the list: the last row of the list sits at its end.
    final box = tester.getRect(row);
    expect(box.top, greaterThanOrEqualTo(viewport.top));
    expect(box.bottom, lessThanOrEqualTo(viewport.bottom));
    expect(harness.backend.highlights.glows.map((g) => g.key), ['tree:june']);
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('a second click held a moment before it is let go is still '
      'a double click: timed from the first release to the second press', (
    tester,
  ) async {
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(1200, 700));
    await settle(tester);
    final at = tester.getCenter(_pin);
    // As an iPad's pointer double click came: a quick first click, 199 ms
    // between, and a second click held 248 ms.
    final first = await tester.startGesture(at, kind: PointerDeviceKind.mouse);
    await tester.pump(const Duration(milliseconds: 51));
    await first.up();
    await tester.pump(const Duration(milliseconds: 199));
    final second = await tester.startGesture(at, kind: PointerDeviceKind.mouse);
    await tester.pump(const Duration(milliseconds: 248));
    await second.up();
    await tester.pump();
    expect(harness.backend.sent.where((m) => m.hasSelectAgent()).length, 1);
    expect(
      harness.backend.sent
          .where((m) => m.hasSetProjectCollapsed())
          .single
          .setProjectCollapsed,
      SetProjectCollapsed(projectId: 'last', collapsed: false),
    );
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('two clicks far apart in time are two single clicks', (
    tester,
  ) async {
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(1200, 700));
    await settle(tester);
    await _click(tester);
    await tester.pump(const Duration(milliseconds: 500));
    await _click(tester);
    await settle(tester);
    expect(harness.backend.sent.where((m) => m.hasSelectAgent()).length, 2);
    expect(
      harness.backend.sent.where((m) => m.hasSetProjectCollapsed()),
      isEmpty,
    );
  });

  testWidgets('two taps by touch are two taps, never a double click', (
    tester,
  ) async {
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(1200, 700));
    await settle(tester);
    await tester.tap(_pin);
    await tester.pump(const Duration(milliseconds: 80));
    await tester.tap(_pin);
    await settle(tester);
    expect(
      harness.backend.sent.where((m) => m.hasSetProjectCollapsed()),
      isEmpty,
    );
  });
}
