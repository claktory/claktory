// A phone's Needs you after a request answered on its own screen: the
// list comes back at the request under it (the one above when it was the
// last), in view, glowing once, with VoiceOver's or TalkBack's focus on it
// once they've moved to the list themselves; on the list's title when
// none is left. Back with it still waiting leaves the list as it was, for
// the platform to put the focus back on the row it came from.
import 'package:factory_app/card_answer.dart' show AnswerDock, CardAnswer;
import 'package:factory_app/inbox.dart'
    show NeedsYouCard, NeedsYouList, screenReaderSettles;
import 'package:factory_app/mobile/needs_you_phone.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

final _base = DateTime.now();

Entry _ask(int seq, int minutesAgo, String title, {bool answered = false}) =>
    Entry(
      seq: Int64(seq),
      timestampMs: Int64(
        _base.subtract(Duration(minutes: minutesAgo)).millisecondsSinceEpoch,
      ),
      askPerson: AskPerson(
        id: 'q$seq',
        title: title,
        state: answered
            ? AskPersonState.ASK_PERSON_STATE_ANSWERED
            : AskPersonState.ASK_PERSON_STATE_PENDING,
      ),
    );

/// June's requests by seq, the newest (highest) first in the list.
Workspace _workspace(List<int> waiting) => Workspace(
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      color: 'green',
      modelAvailable: true,
      waitingSeqs: [for (final seq in waiting) Int64(seq)],
    ),
  ],
  selectedAgentId: 'june',
  highlights: true,
);

String _title(int seq) => 'Request number $seq';

/// What the accessibility channel was told: the nodes VoiceOver's focus
/// was moved to, -1 for a move made while the request's screen was still
/// there (the platform's own screen change, after it, would take it back).
List<int> _focusMoves(WidgetTester tester) {
  final moved = <int>[];
  tester.binding.defaultBinaryMessenger.setMockDecodedMessageHandler<Object?>(
    SystemChannels.accessibility,
    (message) async {
      if (message case {'type': 'focus', 'nodeId': final int node}) {
        final covered = find
            .byType(PhoneNeedsYou, skipOffstage: false)
            .evaluate()
            .isNotEmpty;
        moved.add(covered ? -1 : node);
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
  return moved;
}

Future<Harness> _open(
  WidgetTester tester, {
  int count = 3,
  Size size = const Size(393, 852),
  TargetPlatform platform = TargetPlatform.iOS,
}) async {
  debugDefaultTargetPlatformOverride = platform;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final seqs = [for (var seq = 1; seq <= count; seq++) seq];
  final harness = Harness(_workspace(seqs));
  for (final seq in seqs) {
    harness.backend.entriesById['june/$seq'] = _ask(
      seq,
      100 - seq,
      _title(seq),
    );
  }
  await harness.show(tester, size: size);
  harness.page.value = AppPage.inbox;
  await pumpFrames(tester);
  await tester.pump();
  await pumpFrames(tester);
  return harness;
}

Finder _row(int seq) => find.descendant(
  of: find.byType(NeedsYouList),
  matching: find.text(_title(seq)),
);

/// The row's header, the button VoiceOver lands on.
int _header(WidgetTester tester, int seq) => tester.getSemantics(_row(seq)).id;

/// Answers the request showing with Approve, as its card would, and
/// Claktory accepts it, leaving [waiting].
Future<void> _approve(
  WidgetTester tester,
  Harness harness,
  int seq,
  List<int> waiting,
) async {
  final card = tester.element(find.byType(NeedsYouCard));
  final answer = AnswerDock.of(card)!.answer;
  final field = TextEditingController();
  addTearDown(field.dispose);
  CardAnswer ours() => CardAnswer(
    docked: true,
    field: field,
    typed: false,
    yes: 'Approve',
    no: 'Dismiss',
    onYes: () async {},
    onSubmit: () async {},
    onNo: (_) async {},
  );
  var current = ours();
  void stand() {
    if (!identical(answer.value, current)) answer.value = current = ours();
  }

  answer.addListener(stand);
  addTearDown(() => answer.removeListener(stand));
  answer.value = current;
  await pumpFrames(tester);
  await tester.pump(const Duration(seconds: 2));
  await tester.tap(
    find.descendant(
      of: find.byKey(phoneThumbDockKey),
      matching: find.text('Approve'),
    ),
  );
  await pumpFrames(tester);
  harness.backend.entriesById['june/$seq'] = _ask(
    seq,
    100 - seq,
    _title(seq),
    answered: true,
  );
  await harness.apply(tester, _workspace(waiting));
  await tester.pump(phoneAnsweredFor);
  await pumpFrames(tester);
}

/// Whether [seq]'s row has a glow playing.
bool _glowing(Harness harness, int seq) =>
    harness.backend.highlights.glows.any((glow) => glow.key.endsWith('/$seq'));

void main() {
  testWidgets('answered on its screen, the list comes back at the request '
      'under it, glowing once, VoiceOver on it', (tester) async {
    final handle = tester.ensureSemantics();
    final moved = _focusMoves(tester);
    final harness = await _open(tester);
    // Newest first: 3, 2, 1.
    await tester.tap(_row(2));
    await pumpFrames(tester);
    expect(find.byType(NeedsYouList), findsNothing);

    await _approve(tester, harness, 2, [1, 3]);
    await pumpFrames(tester);
    expect(find.byType(NeedsYouList), findsOneWidget);
    expect(_glowing(harness, 1), isTrue);
    expect(_glowing(harness, 2), isFalse);
    expect(_glowing(harness, 3), isFalse);
    expect(moved, [_header(tester, 1)]);
    await tester.pump(const Duration(seconds: 2));
    handle.dispose();
  });

  testWidgets('the last one answered, the list comes back at the one above', (
    tester,
  ) async {
    final handle = tester.ensureSemantics();
    final moved = _focusMoves(tester);
    final harness = await _open(tester);
    await tester.tap(_row(1));
    await pumpFrames(tester);
    await _approve(tester, harness, 1, [2, 3]);
    await pumpFrames(tester);
    expect(_glowing(harness, 2), isTrue);
    expect(moved, [_header(tester, 2)]);
    await tester.pump(const Duration(seconds: 2));
    handle.dispose();
  });

  testWidgets("on Android, TalkBack's focus goes to the next request too", (
    tester,
  ) async {
    final handle = tester.ensureSemantics();
    final moved = _focusMoves(tester);
    final harness = await _open(tester, platform: TargetPlatform.android);
    await tester.tap(_row(2));
    await pumpFrames(tester);
    await _approve(tester, harness, 2, [1, 3]);
    await pumpFrames(tester);
    expect(moved, [_header(tester, 1)]);
    await tester.pump(const Duration(seconds: 2));
    handle.dispose();
  });

  testWidgets("none left: focus on the list's title", (tester) async {
    final handle = tester.ensureSemantics();
    final moved = _focusMoves(tester);
    final harness = await _open(tester, count: 1);
    await tester.tap(_row(1));
    await pumpFrames(tester);
    await _approve(tester, harness, 1, []);
    await pumpFrames(tester);
    await tester.pump(screenReaderSettles);
    await tester.pump();
    expect(moved, [tester.getSemantics(find.text('Needs you').first).id]);
    await tester.pump(const Duration(seconds: 2));
    handle.dispose();
  });

  testWidgets('the next request out of sight comes into view', (tester) async {
    final handle = tester.ensureSemantics();
    _focusMoves(tester);
    final harness = await _open(tester, count: 12, size: const Size(320, 568));
    // Row 3 at the foot of the screen, 2 under it out of sight.
    Scrollable.ensureVisible(tester.element(_row(3)), alignment: 1);
    await pumpFrames(tester);
    final list = tester.getRect(find.byType(NeedsYouList));
    expect(tester.getRect(_row(2)).top, greaterThan(list.bottom));
    await tester.tap(_row(3));
    await pumpFrames(tester);
    await _approve(tester, harness, 3, [
      for (var seq = 1; seq <= 12; seq++)
        if (seq != 3) seq,
    ]);
    await pumpFrames(tester);
    final row = tester.getRect(_row(2));
    expect(row.top, greaterThanOrEqualTo(list.top));
    expect(row.bottom, lessThanOrEqualTo(list.bottom));
    expect(_glowing(harness, 2), isTrue);
    await tester.pump(const Duration(seconds: 2));
    handle.dispose();
  });

  testWidgets('answered on another device while its screen shows: it says '
      'so, and Done comes back at the next one all the same', (tester) async {
    final handle = tester.ensureSemantics();
    final moved = _focusMoves(tester);
    final harness = await _open(tester);
    await tester.tap(_row(3));
    await pumpFrames(tester);
    harness.backend.entriesById['june/3'] = _ask(
      3,
      97,
      _title(3),
      answered: true,
    );
    await harness.apply(tester, _workspace([1, 2]));
    await pumpFrames(tester);
    await tester.pump(const Duration(seconds: 1));
    await pumpFrames(tester);
    expect(find.byType(NeedsYouList), findsNothing);
    await tester.tap(find.text('Done'));
    await pumpFrames(tester);
    await tester.pump(screenReaderSettles);
    expect(find.byType(NeedsYouList), findsOneWidget);
    expect(_glowing(harness, 2), isTrue);
    expect(moved, [_header(tester, 2)]);
    await tester.pump(const Duration(seconds: 2));
    handle.dispose();
  });

  testWidgets('Back with it still waiting: no glow, VoiceOver left to iOS', (
    tester,
  ) async {
    final handle = tester.ensureSemantics();
    final moved = _focusMoves(tester);
    final harness = await _open(tester);
    await tester.tap(_row(2));
    await pumpFrames(tester);
    await tester.tap(find.bySemanticsLabel('Back').last);
    await pumpFrames(tester);
    await tester.pump(const Duration(seconds: 3));
    expect(find.byType(NeedsYouList), findsOneWidget);
    expect(harness.backend.highlights.glows, isEmpty);
    expect(moved, isEmpty);
    await tester.pump(const Duration(seconds: 2));
    handle.dispose();
  });
}
