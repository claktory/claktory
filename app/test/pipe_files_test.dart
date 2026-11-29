import 'package:factory_app/pipes.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'phone_test.dart' show phone;
import 'viewers_test.dart' show png;

const _inbox = '/Users/me/.factory/pipes/pipe1/inbox';

// A 1×1 PNG.
const _png = [
  137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, //
  1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, //
  65, 84, 120, 156, 99, 248, 15, 4, 0, 9, 251, 3, 253, 227, 85, 242, //
  156, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

Pipe _pipe() => Pipe(
  id: 'pipe1',
  name: 'Acme launch',
  projectId: 'p1',
  state: PipeState.PIPE_STATE_OPEN,
  createdMs: Int64(1000),
  peer: PipePeer(
    claktoryName: "Ana's Claktory",
    ownerName: 'Ana',
    projectName: 'Acme Site',
  ),
  online: true,
);

Workspace _workspace() => Workspace(
  projects: [Project(id: 'p1', name: 'Factory', path: '/Users/me/factory')],
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      projectId: 'p1',
      modelAvailable: true,
      status: AgentStatus.AGENT_STATUS_IDLE,
    ),
  ],
  pipes: [_pipe()],
  selectedPipeId: 'pipe1',
  selectedAgentId: 'june',
);

PipeMessage _received({
  PipeMessageState state = PipeMessageState.PIPE_MESSAGE_STATE_RECEIVED,
}) => PipeMessage(
  seq: Int64(1),
  timestampMs: Int64(1001),
  author: PipeAuthor(
    kind: PipeAuthorKind.PIPE_AUTHOR_KIND_THEIR_AGENT,
    name: 'Bo',
  ),
  text: 'The launch plan and its poster',
  state: state,
  files: [
    PipeFile(name: 'plan.txt', size: Int64(2048), path: '$_inbox/plan.txt'),
    PipeFile(
      name: 'poster.png',
      size: Int64(_png.length),
      path: '$_inbox/poster.png',
    ),
  ],
);

Harness _harness(PipeMessage message) {
  final harness = Harness(_workspace());
  harness.backend.files['$_inbox/poster.png'] = FileContent(
    path: '$_inbox/poster.png',
    mime: 'image/png',
    data: _png,
    size: Int64(_png.length),
  );
  harness.backend.files['$_inbox/plan.txt'] = FileContent(
    path: '$_inbox/plan.txt',
    mime: 'text/plain',
    data: 'Launch on Monday'.codeUnits,
    size: Int64(16),
  );
  harness.backend.pipeChat.load(
    PipeTranscript(pipeId: 'pipe1', messages: [message]),
  );
  return harness;
}

Iterable<String> _reads(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasReadFile()) message.readFile.path,
];

/// A file opened and read: its viewer asks for it once it shows.
Future<void> _read(WidgetTester tester) async {
  await settle(tester);
  await settle(tester);
}

void main() {
  testWidgets("a file from the other side opens in the pipe's place, and "
      'Back and Esc go back to the pipe as it was', (tester) async {
    final harness = _harness(_received());
    final poster = await png(tester, 400, 300);
    harness.backend.files['$_inbox/poster.png'] = FileContent(
      path: '$_inbox/poster.png',
      mime: 'image/png',
      data: poster,
      size: Int64(poster.length),
    );
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);

    // The picture shows itself; the other file is a chip with its size.
    expect(find.byType(Image), findsOneWidget);
    expect(find.text('poster.png'), findsNothing);
    expect(find.text('plan.txt'), findsOneWidget);
    expect(find.text('2.0 KB'), findsOneWidget);

    await tester.tap(find.text('plan.txt'));
    await _read(tester);
    expect(find.text('Launch on Monday', findRichText: true), findsOneWidget);
    expect(find.bySemanticsLabel('Back to Acme launch'), findsOneWidget);
    expect(find.text('The launch plan and its poster'), findsNothing);
    // Not in the agent's layout, which other devices share.
    expect(harness.backend.sent.where((m) => m.hasSetLayout()), isEmpty);

    await tester.tap(find.bySemanticsLabel('Back to Acme launch'));
    await settle(tester);
    expect(find.text('The launch plan and its poster'), findsOneWidget);
    expect(find.text('Launch on Monday', findRichText: true), findsNothing);

    // The picture too, by its thumbnail; Esc goes back, even after a click
    // in the picture took the keys for zooming.
    await tester.tap(find.byType(Image));
    await _read(tester);
    expect(find.bySemanticsLabel('Back to Acme launch'), findsOneWidget);
    expect(find.text('poster.png'), findsWidgets);
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 300)),
    );
    await settle(tester);
    await tester.tap(find.byType(InteractiveViewer));
    await settle(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.bySemanticsLabel('Back to Acme launch'), findsNothing);
    expect(find.text('The launch plan and its poster'), findsOneWidget);
  });

  testWidgets("with the pipe's message box focused, Esc and Back (⌘[) "
      'still go back to the pipe, not past it', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = _harness(_received());
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);
    Future<void> openFromTheBox() async {
      await tester.tap(find.byType(EditableText).last);
      await tester.pump();
      expect(
        tester
            .widget<EditableText>(find.byType(EditableText).last)
            .focusNode
            .hasFocus,
        isTrue,
      );
      await tester.tap(find.text('plan.txt'));
      await _read(tester);
      expect(find.bySemanticsLabel('Back to Acme launch'), findsOneWidget);
    }

    await openFromTheBox();
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await settle(tester);
    expect(find.bySemanticsLabel('Back to Acme launch'), findsNothing);
    expect(find.text('The launch plan and its poster'), findsOneWidget);

    await openFromTheBox();
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.bracketLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await settle(tester);
    expect(find.bySemanticsLabel('Back to Acme launch'), findsNothing);
    expect(find.text('The launch plan and its poster'), findsOneWidget);
    expect(harness.backend.workspace.workspace.selectedPipeId, 'pipe1');
  });

  testWidgets('another pipe chosen shows that pipe, not the file', (
    tester,
  ) async {
    final harness = _harness(_received());
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);
    await tester.tap(find.text('plan.txt'));
    await _read(tester);
    expect(find.bySemanticsLabel('Back to Acme launch'), findsOneWidget);

    final other = _pipe()
      ..id = 'pipe2'
      ..name = 'Bakery';
    await harness.apply(
      tester,
      _workspace()
        ..pipes.add(other)
        ..selectedPipeId = 'pipe2',
    );
    await settle(tester);
    expect(find.bySemanticsLabel('Back to Acme launch'), findsNothing);
    expect(find.text('Bakery'), findsWidgets);
  });

  testWidgets('a message waiting to be let in keeps its files shut, and '
      'says they open once it is', (tester) async {
    final harness = _harness(
      _received(state: PipeMessageState.PIPE_MESSAGE_STATE_HELD_INCOMING),
    );
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);

    // Nothing of theirs is read before the person lets it in.
    expect(find.byType(Image), findsNothing);
    expect(_reads(harness), isEmpty);
    expect(find.text('They open once you let this message in.'), findsOne);
    await tester.tap(find.text('plan.txt · 2.0 KB'));
    await settle(tester);
    expect(_reads(harness), isEmpty);
    expect(find.bySemanticsLabel('Back to Acme launch'), findsNothing);

    // Let in, they open.
    harness.backend.pipeChat.update(
      PipeMessageUpdate(pipeId: 'pipe1', message: _received()),
    );
    await settle(tester);
    expect(find.text('They open once you let this message in.'), findsNothing);
    await tester.tap(find.text('plan.txt'));
    await _read(tester);
    expect(find.text('Launch on Monday', findRichText: true), findsOneWidget);
  });

  testWidgets('on a phone, a file opens as a page over the pipe, and Back '
      'returns to it', (tester) async {
    final harness = _harness(_received());
    await harness.show(tester, size: phone);
    await pumpFrames(tester);
    expect(find.byType(PipeView), findsOneWidget);

    await tester.tap(find.text('plan.txt'));
    await pumpFrames(tester);
    expect(find.text('Launch on Monday', findRichText: true), findsOneWidget);
    expect(harness.backend.sent.where((m) => m.hasSetLayout()), isEmpty);

    await tester.tap(find.bySemanticsLabel('Back').last);
    await pumpFrames(tester);
    expect(find.text('Launch on Monday', findRichText: true), findsNothing);
    expect(find.text('The launch plan and its poster'), findsOneWidget);
  });
}
