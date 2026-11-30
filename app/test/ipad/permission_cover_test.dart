// On a full-width iPad, a first-launch step over the workbench ("What's your
// name?") holds an ask from outside any screen (notifications after the
// first pairing) until the step goes, as on a phone.
import 'package:factory_app/ipad/workbench.dart';
import 'package:factory_app/mobile/permission.dart' show permissionHostCovered;
import 'package:factory_app/name_step.dart' show NameStep;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/shell.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import 'as_ipad.dart';

void main() {
  for (final size in const [Size(1366, 1024), Size(1024, 1366)]) {
    testWidgets('${size.width.round()}×${size.height.round()}: the name '
        'step covers the workbench, and naming uncovers it', (tester) async {
      asIPad();
      final focus = WorkbenchFocus();
      addTearDown(focus.dispose);
      final harness = Harness(
        Workspace(
          agents: [Agent(id: 'rivet', name: 'Rivet', modelAvailable: true)],
          selectedAgentId: 'rivet',
        ),
        named: false,
      );
      await harness.show(
        tester,
        size: size,
        home: WorkbenchScope(
          focus: focus,
          child: const Shell(rail: SizedBox(width: 56)),
        ),
      );
      await pumpFrames(tester);
      expect(find.byType(NameStep), findsOneWidget);
      expect(find.byType(Workbench), findsOneWidget);
      expect(permissionHostCovered, isTrue);

      final store = harness.backend.workspace;
      store.apply(
        store.workspace.deepCopy()..settings = Settings(userName: 'Matt'),
      );
      await pumpFrames(tester);
      expect(find.byType(NameStep), findsNothing);
      expect(find.byType(Workbench), findsOneWidget);
      expect(permissionHostCovered, isFalse);
    });
  }
}
