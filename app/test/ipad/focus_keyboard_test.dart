// Focus mode on an iPad with the on-screen keyboard up: the answer pinned
// at the stage's foot rises above it, field and buttons in reach, a
// review's too at the largest text.
import 'package:factory_app/ipad/workbench.dart'
    show WorkbenchFocus, WorkbenchScope;
import 'package:factory_app/needs_you_focus.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/shell.dart' show Shell;
import 'package:factory_app/viewers/video.dart' show newVideoPlayback;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import 'as_ipad.dart';
import '../video_test.dart' show FakePlayback;

void main() {
  testWidgets('the keyboard up, the answer sits above it', (tester) async {
    asIPad();
    final harness = Harness(
      Workspace(
        agents: [
          Agent(id: 'mista', name: 'Mista', waitingSeqs: [Int64(7)]),
        ],
      ),
    );
    harness.backend.entriesById['mista/7'] = Entry(
      seq: Int64(7),
      timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
      askPerson: AskPerson(id: 'q7', title: 'Question 7'),
    );
    final focus = WorkbenchFocus();
    addTearDown(focus.dispose);
    await harness.show(
      tester,
      size: const Size(1210, 834),
      home: WorkbenchScope(
        focus: focus,
        child: const Shell(rail: SizedBox(width: 56)),
      ),
    );
    await settle(tester);
    setFocusMode(harness.backend, true);
    await settle(tester);
    await settle(tester);
    final dock = find.byKey(const ValueKey('focus-dock'));
    expect(dock, findsOneWidget);

    tester.view.viewInsets = const FakeViewPadding(bottom: 370);
    addTearDown(tester.view.resetViewInsets);
    await settle(tester);
    expect(tester.getRect(dock).bottom, lessThanOrEqualTo(834 - 370));
  });

  testWidgets('at the largest text, with the keyboard up and two lines '
      'typed, a review keeps its answer in sight: the request above the '
      'file scrolls in its share of the stage', (tester) async {
    asIPad();
    tester.platformDispatcher.textScaleFactorTestValue = 3.1;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final harness = Harness(
      Workspace(
        agents: [
          Agent(id: 'mista', name: 'Mista', waitingSeqs: [Int64(7)]),
        ],
      ),
    );
    const path = '/w/plan.md';
    final text = '# Plan\n\nFirst the order.\n'.codeUnits;
    harness.backend
      ..files[path] = FileContent(
        path: path,
        mime: 'text/markdown',
        size: Int64(text.length),
        data: text,
        sha256: 'v1',
      )
      ..entriesById['mista/7'] = Entry(
        seq: Int64(7),
        timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
        askPerson: AskPerson(
          id: 'q7',
          title: 'Review the focus mode redesign before Friday',
          body: 'About 300 words up top, and a mock-up in each section.',
          reviewPath: path,
        ),
      );
    final focus = WorkbenchFocus();
    addTearDown(focus.dispose);
    await harness.show(
      tester,
      size: const Size(1376, 1032),
      home: WorkbenchScope(
        focus: focus,
        child: const Shell(rail: SizedBox(width: 56)),
      ),
    );
    await settle(tester);
    setFocusMode(harness.backend, true);
    await settle(tester);
    await settle(tester);
    final dock = find.byKey(const ValueKey('focus-dock'));
    await tester.enterText(
      find.descendant(of: dock, matching: find.byType(EditableText)),
      'Keep the strip.\nAnd the dock.',
    );
    tester.view.viewInsets = const FakeViewPadding(bottom: 400);
    addTearDown(tester.view.resetViewInsets);
    await settle(tester);
    expect(tester.takeException(), isNull);
    expect(tester.getRect(dock).bottom, lessThanOrEqualTo(1032 - 400));
    for (final label in ['Approve', 'Dismiss']) {
      expect(
        find
            .descendant(of: dock, matching: find.bySemanticsLabel(label))
            .hitTestable(),
        findsOneWidget,
        reason: label,
      );
    }
  });

  testWidgets('at the largest text, the keyboard up, a video under review '
      'squeezed to its timeline still fits', (tester) async {
    asIPad();
    final played = newVideoPlayback;
    newVideoPlayback = FakePlayback.new;
    addTearDown(() {
      newVideoPlayback = played;
      FakePlayback.made.clear();
    });
    tester.platformDispatcher.textScaleFactorTestValue = 3.1;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final harness = Harness(
      Workspace(
        agents: [
          Agent(id: 'mista', name: 'Mista', waitingSeqs: [Int64(7)]),
        ],
      ),
    );
    const path = '/w/review.mp4';
    final text = List<int>.filled(1024, 7);
    harness.backend
      ..files[path] = FileContent(
        path: path,
        mime: 'video/mp4',
        size: Int64(text.length),
        data: text,
        sha256: 'v1',
      )
      ..entriesById['mista/7'] = Entry(
        seq: Int64(7),
        timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
        askPerson: AskPerson(
          id: 'q7',
          title: 'Review the focus mode redesign before Friday',
          body: 'About 300 words up top, and a mock-up in each section.',
          reviewPath: path,
        ),
      );
    final focus = WorkbenchFocus();
    addTearDown(focus.dispose);
    await harness.show(
      tester,
      size: const Size(1376, 1032),
      home: WorkbenchScope(
        focus: focus,
        child: const Shell(rail: SizedBox(width: 56)),
      ),
    );
    await settle(tester);
    setFocusMode(harness.backend, true);
    await settle(tester);
    await settle(tester);
    for (var i = 0; i < 6 || (FakePlayback.made.isEmpty && i < 30); i++) {
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 100)),
      );
      await tester.pump();
    }
    await settle(tester);
    expect(FakePlayback.made, isNotEmpty);
    final dock = find.byKey(const ValueKey('focus-dock'));
    await tester.enterText(
      find.descendant(of: dock, matching: find.byType(EditableText)),
      'Keep the strip.\nAnd the dock.',
    );
    tester.view.viewInsets = const FakeViewPadding(bottom: 500);
    addTearDown(tester.view.resetViewInsets);
    await settle(tester);
    expect(FakePlayback.made, hasLength(1), reason: 'the same player');
    expect(tester.takeException(), isNull);
    expect(tester.getRect(dock).bottom, lessThanOrEqualTo(1032 - 400));
    for (final label in ['Approve', 'Dismiss']) {
      expect(
        find
            .descendant(of: dock, matching: find.bySemanticsLabel(label))
            .hitTestable(),
        findsOneWidget,
        reason: label,
      );
    }
  });
}
