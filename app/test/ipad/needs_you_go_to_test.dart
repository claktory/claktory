// An opened Needs you item's Go to on an iPad: beside the title in words
// only when they fit with room left for the title, else the arrow alone,
// so the head row never runs past the conversation's Needs you drop-down.
import 'package:factory_app/controls.dart';
import 'package:factory_app/inbox.dart';
import 'package:factory_app/ipad/workbench.dart'
    show WorkbenchFocus, WorkbenchScope;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/shell.dart' show Shell;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import 'as_ipad.dart';

void main() {
  testWidgets("in the conversation's Needs you drop-down, an opened review "
      "request's Go to conversation is the arrow alone when its words "
      "don't fit beside the title, and the row stays inside", (tester) async {
    asIPad();
    final review = Entry(
      seq: Int64(1),
      timestampMs: Int64(DateTime(2026, 11, 26, 9).millisecondsSinceEpoch),
      askPerson: AskPerson(
        id: 'q1',
        title: 'Review the menu',
        reviewPath: '/Users/me/bakery/site/menu.md',
        state: AskPersonState.ASK_PERSON_STATE_PENDING,
      ),
    );
    final harness = Harness(
      Workspace(
        projects: [Project(id: 'p1', name: 'Bakery', path: '/Users/me/bakery')],
        agents: [
          Agent(
            id: 'june',
            name: 'June',
            projectId: 'p1',
            modelAvailable: true,
            waitingSeqs: [Int64(1)],
          ),
        ],
        selectedAgentId: 'june',
      ),
    );
    harness.backend.entriesById['june/1'] = review;
    harness.backend.transcript.load(
      Transcript(agentId: 'june', entries: [review]),
    );
    final focus = WorkbenchFocus();
    addTearDown(focus.dispose);
    await harness.show(
      tester,
      size: const Size(1000, 800),
      home: WorkbenchScope(
        focus: focus,
        child: const Shell(rail: SizedBox(width: 56)),
      ),
    );
    await settle(tester);
    await tester.tap(find.text('1 needs you'));
    await settle(tester);
    await tester.tap(
      find
          .descendant(
            of: find.byType(NeedsYouList),
            matching: find.text('Review the menu'),
          )
          .first,
    );
    await settle(tester);
    await settle(tester);

    final goTo = find.byKey(const ValueKey('needs-you-go-to'));
    // The test's font draws each letter as wide as it is tall, so the words
    // (over 300 pt here) never fit a 440 pt drop-down with its title.
    expect(
      tester.widget(goTo),
      isA<GlyphButton>().having(
        (button) => button.label,
        'label',
        'Go to conversation',
      ),
    );
    expect(find.bySemanticsLabel('Go to conversation'), findsOneWidget);
    expect(
      tester.getTopRight(goTo).dx,
      lessThanOrEqualTo(tester.getTopRight(find.byType(NeedsYouList)).dx),
    );
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 30));
  });
}
