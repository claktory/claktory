// Nothing opened from focus mode leaves it, on a Mac and an iPad: a file,
// a picture, a PDF, a video or a made image, from Context's conversation
// (the show line, an attachment, a picture sent), from the request (its
// talk's files, a picture in the document under review) or
// from History (a sealed file) opens over the stage, never in the window
// focus mode hides, and Esc brings back the same request; a link opens the
// browser and leaves focus mode as it is. Go to conversation leaves on
// purpose, keeping the sitting: Back to Needs you, Esc there and ⌘⇧N come
// back to the same request within the hour. A file the agent expands
// meanwhile waits behind focus mode, and Esc or Done brings the window
// back with it, in sight and taking clicks.
import 'dart:convert' show utf8;
import 'dart:io';

import 'package:factory_app/ipad/workbench.dart'
    show WorkbenchFocus, WorkbenchScope;
import 'package:factory_app/layout.dart' show layoutOf, open;
import 'package:factory_app/loopback_forward.dart' show linkLauncher;
import 'package:factory_app/needs_you_focus.dart';
import 'package:factory_app/back_to_needs_you.dart' show BackToNeedsYou;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/review_answer.dart' show ReviewAnswering;
import 'package:factory_app/shell.dart' show Shell;
import 'package:factory_app/viewers/markdown_media.dart' show MarkdownPicture;
import 'package:factory_app/tool_views.dart' show MadeImage;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'ipad/as_ipad.dart';
import 'tool_views_test.dart' show call;
import 'viewers_test.dart' show image, png;

final _now = DateTime.now();

/// June and Mista each wait on a question; Mista's, the newer, is on the
/// stage. June's conversation is the window's.
Workspace _workspace() => Workspace(
  agents: [
    Agent(id: 'june', name: 'June', color: 'violet', waitingSeqs: [Int64(1)]),
    Agent(id: 'mista', name: 'Mista', color: 'green', waitingSeqs: [Int64(7)]),
  ],
  selectedAgentId: 'june',
);

Entry _ask(int seq, int minutesAgo) => Entry(
  seq: Int64(seq),
  timestampMs: Int64(
    _now.subtract(Duration(minutes: minutesAgo)).millisecondsSinceEpoch,
  ),
  askPerson: AskPerson(id: 'q$seq', title: 'Question $seq'),
);

const _picture = '/u/mista/shot.png';
const _made = '/Users/me/.factory/agents/mista/images/c3.png';

Finder _inContext(Finder finder) =>
    find.descendant(of: find.byType(FocusContext), matching: finder);

/// Focus mode, Mista's question on the stage, and Context showing
/// [entries] of Mista's conversation before it.
Future<Harness> _focus(
  WidgetTester tester,
  List<Entry> entries, {
  bool iPad = false,
  bool review = false,
  Entry? ask,
  List<NeedsYouRecord> history = const [],
  Workspace? workspace,
}) async {
  if (iPad) {
    asIPad();
  } else {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
  }
  final harness = Harness(workspace ?? _workspace());
  final pixels = await png(tester, 64, 48);
  harness.backend
    ..appliesLayouts = true
    ..previews[_picture] = image(_picture, pixels)
    ..files[_picture] = image(_picture, pixels)
    ..previews[_made] = image(_made, pixels)
    ..files[_made] = image(_made, pixels)
    ..entriesById['june/1'] = _ask(1, 30)
    ..entriesById['mista/7'] = ask ?? _ask(7, 5)
    ..needsYouHistory = history;
  if (review) {
    const document = '/w/plan.md';
    final text = utf8.encode('# Plan\n\n![The figure](fig.png)\n');
    harness.backend
      ..files[document] = FileContent(
        path: document,
        mime: 'text/markdown',
        size: Int64(text.length),
        data: text,
        sha256: 'v1',
      )
      ..files['/w/fig.png'] = image('/w/fig.png', pixels)
      ..previews['/w/fig.png'] = image('/w/fig.png', pixels)
      ..entriesById['mista/7'] = (_ask(7, 5)..askPerson.reviewPath = document);
  }
  if (iPad) {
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
  } else {
    await harness.show(tester, size: const Size(1440, 900));
  }
  await settle(tester);
  setFocusMode(harness.backend, true);
  await settle(tester);
  harness.backend.watchedTranscript.load(
    Transcript(agentId: 'mista', entries: [...entries, ask ?? _ask(7, 5)]),
  );
  await settle(tester);
  // A review's conversation is hidden until asked for, as the device's
  // setting has it by default, on a Mac and beside an iPad's stage.
  expect(find.byType(FocusContext), review ? findsNothing : findsOneWidget);
  return harness;
}

/// Geist, as the app ships it, so words are as wide as on the device.
Future<void> _loadFonts() async {
  final loader = FontLoader('Geist');
  for (final file in ['Regular', 'Medium', 'SemiBold']) {
    loader.addFont(
      Future.value(
        ByteData.sublistView(File('fonts/Geist-$file.ttf').readAsBytesSync()),
      ),
    );
  }
  await loader.load();
}

void main() {
  setUpAll(_loadFonts);
  tearDown(() => linkLauncher = null);

  for (final iPad in [false, true]) {
    final on = iPad ? 'an iPad' : 'a Mac';

    testWidgets('on $on, the show line in Context opens the file over the '
        'stage', (tester) async {
      final harness = await _focus(tester, [
        call(
          'show',
          {'path': '/w/notes.md'},
          seq: 5,
          details: {
            'path': '/w/notes.md',
            'kind': 'text',
            'pane': 'gone',
            'agent': 'mista',
          },
        ),
      ], iPad: iPad);
      await tester.tap(_inContext(find.text('notes.md')));
      await _overStage(tester, harness, '/w/notes.md');
    });
  }

  for (final name in ['report.pdf', 'clip.mp4', 'notes.txt']) {
    testWidgets('a file sent in the conversation ($name), opened from '
        'Context, opens over the stage', (tester) async {
      final path = '/u/mista/$name';
      final harness = await _focus(tester, [
        Entry(
          seq: Int64(5),
          user: UserText(
            text: 'Have a look',
            attachments: [Attachment(path: path, name: name, size: Int64(10))],
          ),
        ),
      ]);
      await tester.tap(_inContext(find.text(name)));
      await _overStage(tester, harness, path);
    });
  }

  testWidgets('a picture sent in the conversation, opened from Context, '
      'opens over the stage', (tester) async {
    final harness = await _focus(tester, [
      Entry(
        seq: Int64(5),
        user: UserText(
          text: 'Here',
          attachments: [
            Attachment(path: _picture, name: 'shot.png', size: Int64(10)),
          ],
        ),
      ),
    ]);
    await tester.tap(_inContext(find.bySemanticsLabel(RegExp('shot.png'))));
    await _overStage(tester, harness, _picture);
  });

  testWidgets('a picture the agent made, opened from Context, opens over '
      'the stage', (tester) async {
    final harness = await _focus(tester, [
      call(
        'image_generate',
        {'prompt': 'a fox'},
        seq: 5,
        details: {
          'path': _made,
          'mime': 'image/png',
          'width': 64,
          'height': 48,
          'prompt': 'a fox',
        },
      ),
    ]);
    await tester.tap(_inContext(find.byType(MadeImage)));
    await _overStage(tester, harness, _made);
  });

  testWidgets('a picture in the document on the stage for review opens '
      'over the stage', (tester) async {
    final harness = await _focus(tester, const [], review: true);
    for (var i = 0; i < 10; i++) {
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 60)),
      );
      await tester.pump();
    }
    final picture = find.descendant(
      of: find.byType(FocusStage),
      matching: find.byType(MarkdownPicture),
    );
    expect(picture, findsOneWidget);
    await tester.tap(picture);
    await _overStage(tester, harness, '/w/fig.png');
  });

  testWidgets('a link in Context opens the browser, and focus mode stays as '
      'it is', (tester) async {
    final opened = <Uri>[];
    linkLauncher = (url) async {
      opened.add(url);
      return true;
    };
    final harness = await _focus(tester, [
      Entry(
        seq: Int64(5),
        assistant: AssistantText(
          text: 'Read [the docs](https://example.com/docs).',
        ),
      ),
    ]);
    final sent = harness.backend.sent.length;
    await tester.tapOnText(find.textRange.ofSubstring('the docs'));
    await settle(tester);
    expect(opened, [Uri.parse('https://example.com/docs')]);
    expect(focusModeOf(harness.backend).value, isTrue);
    expect(find.byType(FocusContext), findsOneWidget);
    expect(
      harness.backend.sent
          .skip(sent)
          .where((m) => m.hasSetLayout() || m.hasSelectAgent()),
      isEmpty,
    );
  });

  for (final iPad in [false, true]) {
    testWidgets('on ${iPad ? 'an iPad' : 'a Mac'}, a document under review '
        'is open on the stage, answering its request, with no Review', (
      tester,
    ) async {
      await _focus(tester, const [], review: true, iPad: iPad);
      final stage = find.byType(FocusStage);
      expect(
        find.descendant(of: stage, matching: find.byType(ReviewAnswering)),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: stage,
          matching: find.text('Review', skipOffstage: false),
          skipOffstage: false,
        ),
        findsNothing,
      );
      expect(find.byType(StageViewer), findsNothing);
    });
  }

  testWidgets("a file the person sent in a request's talk opens over the "
      'stage', (tester) async {
    final harness = await _focus(
      tester,
      const [],
      ask: _ask(7, 5)
        ..askPerson.thread.add(
          AskThreadMessage(
            text: 'This one',
            attachments: [
              Attachment(
                path: '/u/me/notes.txt',
                name: 'notes.txt',
                size: Int64(9),
              ),
            ],
          ),
        ),
    );
    final file = find.descendant(
      of: find.byType(FocusStage),
      matching: find.text('notes.txt'),
    );
    await tester.ensureVisible(file);
    await tester.tap(file);
    await _overStage(tester, harness, '/u/me/notes.txt');
  });

  testWidgets('a sealed file on a History card opens over the stage', (
    tester,
  ) async {
    final harness = await _focus(
      tester,
      const [],
      history: [
        NeedsYouRecord(
          kind: NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_SEALED,
          agentId: 'mista',
          agentName: 'Mista',
          seq: Int64(3),
          title: 'Mista sealed passline.md',
          sealedPath: '/w/passline.md',
          outcome: NeedsYouOutcome.NEEDS_YOU_OUTCOME_CHANGED,
          decidedMs: Int64(_now.millisecondsSinceEpoch),
        ),
      ],
    );
    final queue = find.byType(FocusQueue);
    await tester.tap(
      find.descendant(of: queue, matching: find.text('History')),
    );
    await settle(tester);
    await tester.pump(const Duration(seconds: 1));
    await settle(tester);
    await tester.tap(
      find.descendant(
        of: queue,
        matching: find.text('Mista sealed passline.md'),
      ),
    );
    await settle(tester);
    await tester.tap(find.text('Open file').hitTestable());
    await settle(tester);
    expect(focusModeOf(harness.backend).value, isTrue);
    expect(
      find.byWidgetPredicate(
        (widget) => widget is StageViewer && widget.path == '/w/passline.md',
      ),
      findsOneWidget,
    );
    expect(
      harness.backend.sent.where((m) => m.hasSetLayout() || m.hasSelectAgent()),
      isEmpty,
    );
  });

  group('Go to conversation keeps the sitting', () {
    final band = find.byType(BackToNeedsYou);
    final backTo = find.text('Back to Needs you');

    /// June's question on the stage (the second), then Go to
    /// conversation: June's conversation, with the band.
    Future<Harness> leave(WidgetTester tester) async {
      final harness = await _focus(tester, const []);
      focusSessionOf(harness.backend)!.next();
      await settle(tester);
      expect(focusSessionOf(harness.backend)!.current!.agentId, 'june');
      await tester.tap(find.text('Go to conversation').hitTestable().first);
      await settle(tester);
      expect(focusModeOf(harness.backend).value, isFalse);
      expect(
        harness.backend.sent
            .lastWhere((m) => m.hasSelectAgent())
            .selectAgent
            .agentId,
        'june',
      );
      expect(band, findsWidgets);
      expect(backTo.hitTestable(), findsOneWidget);
      return harness;
    }

    void onJune(Harness harness) {
      expect(focusModeOf(harness.backend).value, isTrue);
      final current = focusSessionOf(harness.backend)!.current!;
      expect((current.agentId, current.seq), ('june', 1));
      expect(backTo, findsNothing);
    }

    Future<void> focusKey(WidgetTester tester) async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
    }

    testWidgets('Back to Needs you returns to the same request', (
      tester,
    ) async {
      final harness = await leave(tester);
      await tester.tap(backTo);
      await settle(tester);
      onJune(harness);
    });

    testWidgets('Esc that nothing else takes returns to it', (tester) async {
      final harness = await leave(tester);
      FocusManager.instance.primaryFocus?.unfocus();
      await settle(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester);
      onJune(harness);
    });

    testWidgets('⌘⇧N within the hour returns to it; after, it starts at '
        'the top', (tester) async {
      final harness = await leave(tester);
      await tester.pump(const Duration(minutes: 50));
      await focusKey(tester);
      onJune(harness);

      await tester.tap(find.text('Go to conversation').hitTestable().first);
      await settle(tester);
      await tester.pump(const Duration(minutes: 61));
      await settle(tester);
      expect(focusAwayOf(harness.backend), isNull);
      await focusKey(tester);
      expect(focusSessionOf(harness.backend)!.current!.agentId, 'mista');
    });

    testWidgets("its agent's browser, opened from Context, leaves as Go "
        'to conversation does', (tester) async {
      final harness = await _focus(
        tester,
        [
          Entry(
            seq: Int64(6),
            reply: Int64(6),
            toolCall: ToolCall(
              callId: 'c6',
              name: 'browser_watch',
              input: '{}',
              output: 'Showing your browser beside your conversation.',
              details: '{"agent":"mista","pane":"browser-1"}',
              state: ToolCallState.TOOL_CALL_STATE_DONE,
            ),
          ),
        ],
        workspace: _workspace()
          ..agentBrowsers.add(
            AgentBrowser(
              agentId: 'mista',
              state: AgentBrowserState.AGENT_BROWSER_STATE_WARM,
            ),
          ),
      );
      expect(_inContext(find.text('Live, watch only')), findsOneWidget);
      await tester.tap(
        _inContext(find.text('the browser', findRichText: true)),
      );
      await settle(tester);
      expect(focusModeOf(harness.backend).value, isFalse);
      expect(
        harness.backend.sent
            .lastWhere((m) => m.hasSelectAgent())
            .selectAgent
            .agentId,
        'mista',
      );
      await harness.apply(
        tester,
        harness.backend.workspace.workspace.deepCopy()
          ..selectedAgentId = 'mista',
      );
      await settle(tester);
      await tester.tap(backTo.hitTestable());
      await settle(tester);
      expect(focusModeOf(harness.backend).value, isTrue);
      final current = focusSessionOf(harness.backend)!.current!;
      expect((current.agentId, current.seq), ('mista', 7));
    });

    testWidgets('only the conversation it went to has the band', (
      tester,
    ) async {
      final harness = await leave(tester);
      await harness.apply(
        tester,
        harness.backend.workspace.workspace.deepCopy()
          ..selectedAgentId = 'mista',
      );
      await settle(tester);
      expect(backTo, findsNothing);
    });

    testWidgets('Done ends the sitting', (tester) async {
      final harness = await _focus(tester, const []);
      focusSessionOf(harness.backend)!.next();
      await settle(tester);
      await tester.tap(find.text('Done').hitTestable().first);
      await settle(tester);
      expect(backTo, findsNothing);
      await focusKey(tester);
      expect(focusSessionOf(harness.backend)!.current!.agentId, 'mista');
    });
  });

  for (final how in ['Esc', 'Done']) {
    testWidgets('a file its agent expands while focus mode is on waits; '
        '$how leaves, and the file is there, in sight, taking clicks', (
      tester,
    ) async {
      final harness = await _focus(tester, const []);
      final opened = harness.backend.workspace.workspace.deepCopy()
        ..selectedAgentId = 'mista';
      final mista = opened.agents.firstWhere((agent) => agent.id == 'mista');
      final file = open(layoutOf(mista), '/w/round6.png');
      mista
        ..layout = file.root
        ..layoutFocus = file.paneId;
      harness.backend.workspace.apply(opened);
      await settle(tester);
      await tester.pump(const Duration(seconds: 1));
      if (how == 'Esc') {
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      } else {
        await tester.tap(find.text('Done').hitTestable().first);
      }
      await settle(tester);
      await tester.pump(const Duration(seconds: 1));
      expect(focusModeOf(harness.backend).value, isFalse);
      final back = find.text('Back to Mista');
      expect(back.hitTestable(), findsOneWidget);
      for (final opacity in tester.widgetList<Opacity>(
        find.ancestor(of: back, matching: find.byType(Opacity)),
      )) {
        expect(opacity.opacity, 1);
      }
      await tester.tap(back);
      await settle(tester);
      expect(back, findsNothing);
    });
  }
}

/// [path] is over the stage, focus mode on, nothing asked of the window
/// (no agent selected, no layout changed); Esc closes it, back to Mista's
/// request.
Future<void> _overStage(
  WidgetTester tester,
  Harness harness,
  String path, {
  ({String agentId, int seq})? review,
}) async {
  await settle(tester);
  expect(focusModeOf(harness.backend).value, isTrue);
  final viewer = find.byWidgetPredicate(
    (widget) => widget is StageViewer && widget.path == path,
  );
  expect(viewer, findsOneWidget);
  expect(tester.widget<StageViewer>(viewer).review, review);
  expect(
    harness.backend.sent.where((m) => m.hasSetLayout() || m.hasSelectAgent()),
    isEmpty,
  );
  await tester.sendKeyEvent(LogicalKeyboardKey.escape);
  await settle(tester);
  expect(viewer, findsNothing);
  expect(focusModeOf(harness.backend).value, isTrue);
  final current = focusSessionOf(harness.backend)!.current!;
  expect((current.agentId, current.seq), ('mista', 7));
}
