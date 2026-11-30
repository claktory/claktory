// The switch at the top of a lead's checklist page on a phone: its own
// list or its team's, each a finger's target, a change only when the other
// is tapped, and at the largest text the two share the screen's width
// rather than run off it.
import 'package:factory_app/mobile/checklist_scope.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'app_test.dart' show workspace;

Future<List<bool>> _show(
  WidgetTester tester, {
  String lead = 'Bruno',
  bool team = false,
  Size size = const Size(393, 852),
}) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final changes = <bool>[];
  await Harness(workspace()).show(
    tester,
    size: size,
    home: Padding(
      padding: const EdgeInsets.all(16),
      child: Align(
        alignment: Alignment.topLeft,
        child: PhoneChecklistScope(
          lead: lead,
          team: team,
          onChanged: changes.add,
        ),
      ),
    ),
  );
  await pumpFrames(tester);
  return changes;
}

Finder _segment(String which) => find.byKey(ValueKey('checklist-scope-$which'));

void main() {
  testWidgets('each segment is a finger tall; tapping Team asks for it, '
      'tapping the one chosen asks nothing', (tester) async {
    final changes = await _show(tester);
    expect(tester.getSize(_segment('own')).height, greaterThanOrEqualTo(44));
    expect(tester.getSize(_segment('team')).height, greaterThanOrEqualTo(44));
    final span =
        tester.getTopRight(_segment('team')).dx -
        tester.getTopLeft(_segment('own')).dx;
    expect(span, lessThan(393 / 2), reason: "at its words' width");
    await tester.tap(_segment('own'));
    await tester.pump();
    expect(changes, isEmpty);
    await tester.tap(_segment('team'));
    await tester.pump();
    expect(changes, [true]);
  });

  testWidgets('VoiceOver hears two choices, the chosen one selected', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    await _show(tester, team: true);
    expect(
      tester.getSemantics(_segment('team')),
      isSemantics(
        label: 'Team',
        isButton: true,
        isSelected: true,
        isInMutuallyExclusiveGroup: true,
        isEnabled: true,
        hasEnabledState: true,
        hasSelectedState: true,
        hasTapAction: true,
      ),
    );
    expect(
      tester.getSemantics(_segment('own')),
      isSemantics(
        label: 'Bruno',
        isButton: true,
        isSelected: false,
        isInMutuallyExclusiveGroup: true,
        isEnabled: true,
        hasEnabledState: true,
        hasSelectedState: true,
        hasTapAction: true,
      ),
    );
    semantics.dispose();
  });

  testWidgets('a long name at the largest text on an SE: the two share the '
      'width, nothing runs off', (tester) async {
    tester.platformDispatcher.textScaleFactorTestValue = 3.1;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await _show(tester, lead: 'Speedwagon', size: const Size(320, 568));
    expect(tester.takeException(), isNull);
    expect(
      tester.getTopRight(_segment('team')).dx,
      lessThanOrEqualTo(320 - 16),
    );
    expect(
      tester.getSize(_segment('own')).width,
      closeTo(tester.getSize(_segment('team')).width, 1),
    );
  });
}
