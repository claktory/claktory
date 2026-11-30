// A review request on an iPhone's own page in Needs you whose file doesn't
// open: Approve waits, and the thumb row says why, as the Mac's dock and
// the viewer's review bar do.
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/inbox.dart' show NeedsYouList;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _why =
    "Can't open plan.md. You can approve once it opens, and reply or "
    'dismiss now.';

void main() {
  for (final keyboard in [false, true]) {
    testWidgets("a review whose file doesn't open says why Approve waits"
        '${keyboard ? ', the keyboard up too' : ''}', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(
        Workspace(
          agents: [
            Agent(
              id: 'june',
              name: 'June',
              modelAvailable: true,
              waitingSeqs: [Int64(1)],
            ),
          ],
          selectedAgentId: 'june',
        ),
      );
      harness.backend.entriesById['june/1'] = Entry(
        seq: Int64(1),
        timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
        askPerson: AskPerson(
          id: 'q1',
          title: 'Review the plan',
          reviewPath: '/work/docs/plan.md',
        ),
      );
      await harness.show(tester, size: const Size(375, 667));
      harness.page.value = AppPage.inbox;
      await pumpFrames(tester);
      await tester.tap(
        find.descendant(
          of: find.byType(NeedsYouList),
          matching: find.text('Review the plan'),
        ),
      );
      await pumpFrames(tester);
      await tester.pump(const Duration(milliseconds: 300));
      await pumpFrames(tester);
      final approve = tester.widget<Button>(
        find.ancestor(of: find.text('Approve'), matching: find.byType(Button)),
      );
      expect(approve.onPressed, isNull);
      if (keyboard) {
        await tester.tap(find.byType(EditableText).last);
        await pumpFrames(tester);
      }
      expect(find.text(_why), findsOneWidget);
      expect(find.text(_why).hitTestable(), findsOneWidget);
    });
  }
}
