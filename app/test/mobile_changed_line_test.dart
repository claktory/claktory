// A reworked file under review on an iPhone: "This changed since you last
// looked." at the top of its page, inside the file's own scroll, a
// finger's height and a button to VoiceOver ("Go to the first change")
// that brings the first change into view; only when Claktory says the file
// changed, and plain words when it can't say what changed.
import 'dart:convert';

import 'package:factory_app/mobile/changed_line.dart';
import 'package:factory_app/mobile/navigation.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'ipad/window_fixtures.dart' show TextFactor;
import 'panes_test.dart' show beside, snapshot;
import 'phone_sizes_test.dart' show loadGeist;
import 'viewers_test.dart' show png;

const _plan = '/w/plan.md';

final _paragraphs = [for (var i = 1; i <= 40; i++) 'Paragraph $i of the plan.'];

FileContent _file() {
  final body = '# The plan\n\n${_paragraphs.join('\n\n')}\n';
  return FileContent(
    path: _plan,
    mime: 'text/markdown',
    size: Int64(utf8.encode(body).length),
    data: utf8.encode(body),
    sha256: 'new',
  );
}

Entry _ask({ReviewSince? since}) => Entry(
  seq: Int64(7),
  askPerson: AskPerson(
    id: 'q1',
    title: 'Review the release plan',
    state: AskPersonState.ASK_PERSON_STATE_PENDING,
    reviewPath: _plan,
    reviewSince: since,
  ),
);

PhoneRoutes _routes(WidgetTester tester) =>
    tester.widget<PhoneRoutesScope>(find.byType(PhoneRoutesScope)).routes;

Future<Harness> _page(
  WidgetTester tester, {
  ReviewSince? since,
  bool markupOnly = false,
}) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final workspace = snapshot()
    ..selectedAgentId = 'a1'
    ..agents.firstWhere((agent) => agent.id == 'a1').waitingSeqs.add(Int64(7));
  final harness = Harness(workspace);
  final rendered = ['The plan', ..._paragraphs].join('\n');
  final at = rendered.indexOf('Paragraph 30 ');
  harness.backend
    ..appliesLayouts = true
    ..files[_plan] = _file()
    ..entriesById['a1/7'] = _ask(since: since)
    ..reviewDiffs['a1/7'] = ReviewFileDiff(
      sha256: 'new',
      changes: [
        if (!markupOnly)
          ReviewChange(
            firstLine: 61,
            lines: 1,
            removed: 1,
            rendered: TextAnchor(start: at, end: at + 12),
          ),
      ],
    );
  tester.view.padding = const FakeViewPadding(top: 59, bottom: 34);
  await harness.show(tester, size: const Size(393, 852));
  await pumpFrames(tester);
  expect(_routes(tester).showFile('a1', _plan), isTrue);
  for (var i = 0; i < 5; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 50)),
    );
    await pumpFrames(tester);
  }
  return harness;
}

void main() {
  testWidgets('the line tops the file, scrolls away with it, and takes you '
      'to the first change', (tester) async {
    final semantics = tester.ensureSemantics();
    final harness = await _page(
      tester,
      since: ReviewSince(seenMs: Int64(1), seenSha256: 'old', diffable: true),
    );
    final line = find.byType(PhoneChangedLine);
    expect(line, findsOneWidget);
    final top = tester.getRect(line);
    expect(top.height, greaterThanOrEqualTo(44));
    // Above the file's first words.
    expect(
      top.bottom,
      lessThanOrEqualTo(tester.getRect(find.text('The plan')).top),
    );
    expect(find.bySemanticsLabel(changedSinceAction), findsOneWidget);
    expect(
      tester.getRect(find.text('Paragraph 30 of the plan.')).top,
      greaterThan(852),
    );

    final moved = <int>[];
    tester.binding.defaultBinaryMessenger.setMockDecodedMessageHandler<Object?>(
      SystemChannels.accessibility,
      (message) async {
        if (message case {'type': 'focus', 'nodeId': final int node}) {
          moved.add(node);
        }
        return null;
      },
    );
    addTearDown(
      () => tester.binding.defaultBinaryMessenger
          .setMockDecodedMessageHandler<Object?>(
            SystemChannels.accessibility,
            null,
          ),
    );
    await tester.tap(line);
    await pumpFrames(tester);
    await tester.pump(const Duration(seconds: 1));
    expect(
      harness.backend.sent.where((sent) => sent.hasDiffReviewFile()),
      hasLength(1),
    );
    // The change in view; the line gone up with the file.
    expect(find.text('Paragraph 30 of the plan.'), findsOneWidget);
    expect(
      tester.getRect(find.text('Paragraph 30 of the plan.')).top,
      lessThan(852 / 2),
    );
    expect(tester.getRect(line).bottom, lessThan(top.top));
    // VoiceOver lands on the change too.
    expect(moved, [
      tester.getSemantics(find.text('Paragraph 30 of the plan.')).id,
    ]);
    semantics.dispose();
  });

  testWidgets("a file Claktory can't compare: the words alone, no button", (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    await _page(
      tester,
      since: ReviewSince(seenMs: Int64(1), seenSha256: 'old', diffable: false),
    );
    expect(find.text(changedSinceWords), findsOneWidget);
    expect(find.bySemanticsLabel(changedSinceAction), findsNothing);
    semantics.dispose();
  });

  testWidgets('only the markup changed: the words alone, no button', (
    tester,
  ) async {
    final semantics = tester.ensureSemantics();
    final harness = await _page(
      tester,
      since: ReviewSince(seenMs: Int64(1), seenSha256: 'old', diffable: true),
      markupOnly: true,
    );
    expect(
      harness.backend.sent.where((sent) => sent.hasDiffReviewFile()),
      hasLength(1),
    );
    expect(find.text(changedSinceWords), findsOneWidget);
    expect(find.bySemanticsLabel(changedSinceAction), findsNothing);
    semantics.dispose();
  });

  testWidgets("unchanged since you last looked, or never looked: no line", (
    tester,
  ) async {
    await _page(tester);
    expect(find.byType(PhoneChangedLine), findsNothing);
    expect(find.text(changedSinceWords), findsNothing);
  });

  testWidgets('above a picture on a turned phone, it goes with the page\'s '
      'chrome, so the picture can have the whole screen', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    const chart = '/w/chart.png';
    final harness = Harness(
      snapshot(layout: beside('image', chart))
        ..selectedAgentId = 'a1'
        ..agents
            .firstWhere((agent) => agent.id == 'a1')
            .waitingSeqs
            .add(Int64(7)),
    );
    harness.backend.appliesLayouts = true;
    tester.view.padding = const FakeViewPadding(left: 59, right: 59);
    await harness.show(tester, size: const Size(852, 393));
    await pumpFrames(tester);
    final data = await png(tester, 400, 200);
    harness.backend
      ..files[chart] = FileContent(
        path: chart,
        mime: 'image/png',
        size: Int64(data.length),
        data: data,
        sha256: 'new',
      )
      ..entriesById['a1/7'] = Entry(
        seq: Int64(7),
        askPerson: AskPerson(
          id: 'q1',
          title: 'Review the chart',
          state: AskPersonState.ASK_PERSON_STATE_PENDING,
          reviewPath: chart,
          reviewSince: ReviewSince(seenMs: Int64(1), seenSha256: 'old'),
        ),
      );
    _routes(tester).showFile('a1', chart);
    await pumpFrames(tester);
    expect(find.text(changedSinceWords), findsOneWidget);
    await tester.tapAt(const Offset(426, 200));
    await pumpFrames(tester);
    expect(find.text(changedSinceWords), findsNothing);
    expect(find.byKey(const ValueKey('phone-review-bar')), findsNothing);
    await tester.tapAt(const Offset(426, 200));
    await pumpFrames(tester);
    expect(find.text(changedSinceWords), findsOneWidget);
  });

  // In the app's own type, so the words wrap where they would.
  group('in Geist', () {
    setUpAll(loadGeist);

    testWidgets('above a picture on an upright iPhone SE at the largest size, '
        'it takes two lines at most, leaving the picture its room', (
      tester,
    ) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      tester.platformDispatcher.textScaleFactorTestValue = TextFactor.ax5;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      const chart = '/w/chart.png';
      final harness = Harness(
        snapshot(layout: beside('image', chart))
          ..selectedAgentId = 'a1'
          ..agents
              .firstWhere((agent) => agent.id == 'a1')
              .waitingSeqs
              .add(Int64(7)),
      );
      harness.backend.appliesLayouts = true;
      tester.view.padding = const FakeViewPadding(top: 20);
      await harness.show(tester, size: const Size(375, 667));
      await pumpFrames(tester);
      final data = await png(tester, 400, 200);
      harness.backend
        ..files[chart] = FileContent(
          path: chart,
          mime: 'image/png',
          size: Int64(data.length),
          data: data,
          sha256: 'new',
        )
        ..entriesById['a1/7'] = Entry(
          seq: Int64(7),
          askPerson: AskPerson(
            id: 'q1',
            title: 'Review the chart',
            state: AskPersonState.ASK_PERSON_STATE_PENDING,
            reviewPath: chart,
            reviewSince: ReviewSince(seenMs: Int64(1), seenSha256: 'old'),
          ),
        );
      _routes(tester).showFile('a1', chart);
      await pumpFrames(tester);
      final words = find.text(changedSinceWords);
      expect(words, findsOneWidget);
      final style = tester.widget<Text>(words).style!;
      final line = style.fontSize! * overMediaMostScale * style.height!;
      expect(tester.getSize(words).height, lessThanOrEqualTo(line * 2 + 1));
      expect(tester.takeException(), isNull);
    });
  });
}
