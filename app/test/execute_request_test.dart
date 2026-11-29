// An Execute request on an iPhone, run from its own page: it says the
// command runs on the Mac, its field and Dismiss · Execute are the thumb
// row, and once Execute is taken the page stays, showing the run as it
// goes (the last 20 lines, the rest under Show all), with Done alone under
// the thumb; felt and said once as it ends. Done, or leaving the page,
// takes it out of Needs you.
import 'package:factory_app/command_card.dart';
import 'package:factory_app/connections.dart' show parsePairingCode;
import 'package:factory_app/inbox.dart' show NeedsYouList;
import 'package:factory_app/needs_you_focus.dart' show FocusStage;
import 'package:factory_app/mobile/needs_you_phone.dart' show phoneThumbDockKey;
import 'package:factory_app/name_role_line.dart' show NameRoleLine;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _key = 'agent:kit/4';

Workspace _workspace({bool waiting = true}) => Workspace(
  agents: [
    Agent(
      id: 'kit',
      name: 'Kit',
      role: 'DevOps',
      modelAvailable: true,
      waitingSeqs: [if (waiting) Int64(4)],
    ),
  ],
);

Entry _card({
  AskPersonState? state,
  CommandRun? run,
  String machine = "Matt's Mac Studio",
}) => Entry(
  seq: Int64(4),
  timestampMs: Int64(DateTime.now().millisecondsSinceEpoch - 60000),
  askPerson: AskPerson(
    id: 'ask4',
    title: 'Free up space on the build disk',
    state: state ?? AskPersonState.ASK_PERSON_STATE_PENDING,
    revision: 1,
    command: AskCommand(
      command: 'rm -rf ~/Library/Caches/bakery-build/*',
      cwd: '/Users/me/bakery',
      machine: machine,
      timeoutSeconds: 120,
      run: run,
    ),
  ),
);

String _lines(int count) =>
    '${[for (var i = 1; i <= count; i++) 'line $i'].join('\n')}\n';

/// What was felt and said, as the platform hears it.
class _Felt {
  final haptics = <String>[];
  final said = <String>[];
}

Future<(Harness, _Felt)> _openRequest(WidgetTester tester) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final felt = _Felt();
  final messenger = tester.binding.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
    if (call.method == 'HapticFeedback.vibrate') {
      felt.haptics.add('${call.arguments}');
    }
    return null;
  });
  addTearDown(
    () => messenger.setMockMethodCallHandler(SystemChannels.platform, null),
  );
  messenger.setMockDecodedMessageHandler<dynamic>(
    SystemChannels.accessibility,
    (message) async {
      final data = (message as Map)['data'];
      if (message['type'] == 'announce' && data is Map) {
        felt.said.add('${data['message']}');
      }
      return null;
    },
  );
  addTearDown(
    () => messenger.setMockDecodedMessageHandler<dynamic>(
      SystemChannels.accessibility,
      null,
    ),
  );
  // The app on an iPhone, its Claktory on the Mac.
  final harness = Harness(_workspace(), localBackend: false);
  harness.connections.use(
    parsePairingCode('factory://?t=${'a' * 64}&name=studio&e=${'c' * 64}')!,
  );
  harness.backend.workspace.apply(_workspace());
  harness.backend.entriesById['kit/4'] = _card();
  await harness.show(tester, size: const Size(393, 852));
  harness.page.value = AppPage.inbox;
  await pumpFrames(tester);
  await tester.pump();
  await pumpFrames(tester);
  await tester.tap(
    find.descendant(
      of: find.byType(NeedsYouList),
      matching: find.textContaining('Run this command'),
    ),
  );
  await pumpFrames(tester);
  // Past the moment a new card takes nothing.
  await tester.pump(const Duration(seconds: 2));
  return (harness, felt);
}

Finder _inDock(String text) => find.descendant(
  of: find.byKey(phoneThumbDockKey),
  matching: find.text(text),
);

/// Execute pressed and taken: the request stops waiting, its run begun.
Future<void> _execute(
  WidgetTester tester,
  Harness harness, {
  required String output,
}) async {
  await tester.tap(_inDock('Execute'));
  await pumpFrames(tester);
  expect(harness.last.answerAsk.confirmed, isTrue);
  harness.backend.entriesById['kit/4'] = _card(
    state: AskPersonState.ASK_PERSON_STATE_ANSWERED,
    run: CommandRun(
      state: CommandRunState.COMMAND_RUN_STATE_RUNNING,
      startedMs: Int64(DateTime.now().millisecondsSinceEpoch),
      device: "Matt's iPhone",
      waiting: "Waiting for Touch ID on Matt's Mac Studio.",
      output: output,
    ),
  );
  await harness.apply(tester, _workspace(waiting: false));
  await pumpFrames(tester);
  await tester.pump(const Duration(seconds: 1));
  await pumpFrames(tester);
}

bool _answered(ClientMessage message) => message.hasAnswerAsk();

void main() {
  testWidgets('it says it runs on the Mac; once taken the page stays with '
      'the run and Done, felt and said once as it ends; Done leaves', (
    tester,
  ) async {
    final (harness, felt) = await _openRequest(tester);
    expect(find.text('It runs there, not on this iPhone.'), findsOneWidget);
    expect(find.text('Kit asks to run a command'), findsNothing);
    expect(_inDock('Dismiss'), findsOneWidget);
    expect(_inDock('Execute'), findsOneWidget);
    expect(
      find.descendant(
        of: find.byKey(phoneThumbDockKey),
        matching: find.bySemanticsLabel(
          'Why not? Kit sees this only if you dismiss.',
        ),
      ),
      findsOneWidget,
    );

    await _execute(tester, harness, output: _lines(30));
    final shown = CommandRunsShown.of(harness.backend);
    expect(shown.shows(_key), isTrue);
    expect(find.byType(NeedsYouList), findsNothing);
    expect(find.textContaining('Running · '), findsOneWidget);
    expect(
      find.text("Waiting for Touch ID on Matt's Mac Studio."),
      findsOneWidget,
    );
    expect(
      _inDock('Kit sees what it prints. It keeps running if you leave.'),
      findsOneWidget,
    );
    expect(_inDock('Done'), findsOneWidget);
    expect(_inDock('Execute'), findsNothing);
    expect(find.text('Ran'), findsNothing);
    expect(felt.haptics, ['HapticFeedbackType.lightImpact']);
    // The command in one line, the last 20 lines of what it printed.
    expect(find.textContaining('line 30'), findsOneWidget);
    expect(find.textContaining('line 10\n'), findsNothing);
    expect(find.bySemanticsLabel('Copy output'), findsOneWidget);

    // The whole of it on a page of its own; Back, the request again.
    await tester.ensureVisible(find.text('Show all'));
    await pumpFrames(tester);
    await tester.tap(find.text('Show all'));
    await pumpFrames(tester);
    expect(find.text('Output'), findsOneWidget);
    expect(find.textContaining('line 1\n'), findsOneWidget);
    await tester.tap(find.bySemanticsLabel('Back').last);
    await pumpFrames(tester);
    expect(shown.shows(_key), isTrue, reason: 'covered, not left');

    // It ends: fetched again while it goes, said and felt once.
    harness.backend.entriesById['kit/4'] = _card(
      state: AskPersonState.ASK_PERSON_STATE_ANSWERED,
      run: CommandRun(
        state: CommandRunState.COMMAND_RUN_STATE_EXITED,
        durationMs: Int64(4200),
        device: "Matt's iPhone",
        output: _lines(30),
      ),
    );
    await tester.pump(commandRunFetchEvery);
    await pumpFrames(tester);
    expect(find.text('Finished · 4.2s', findRichText: true), findsOneWidget);
    expect(_inDock('Kit sees what it printed.'), findsOneWidget);
    expect(felt.said, ['Finished']);
    expect(felt.haptics.last, 'HapticFeedbackType.successNotification');
    await tester.pump(const Duration(seconds: 3));
    expect(felt.said, ['Finished'], reason: 'once');

    await tester.tap(_inDock('Done'));
    await pumpFrames(tester);
    await tester.pump(const Duration(seconds: 1));
    await pumpFrames(tester);
    expect(shown.shows(_key), isFalse);
    expect(find.byType(NeedsYouList), findsOneWidget);
  });

  testWidgets('a non-zero exit is a warning to feel', (tester) async {
    final (harness, felt) = await _openRequest(tester);
    await _execute(tester, harness, output: 'oops\n');
    expect(find.text('Show all'), findsNothing);
    harness.backend.entriesById['kit/4'] = _card(
      state: AskPersonState.ASK_PERSON_STATE_ANSWERED,
      run: CommandRun(
        state: CommandRunState.COMMAND_RUN_STATE_EXITED,
        exitCode: 1,
        durationMs: Int64(3400),
        output: 'oops\n',
      ),
    );
    await tester.pump(commandRunFetchEvery);
    await pumpFrames(tester);
    expect(felt.said, ['Exited with code 1']);
    expect(felt.haptics.last, 'HapticFeedbackType.warningNotification');
    await tester.tap(_inDock('Done'));
    await pumpFrames(tester);
    await tester.pump(const Duration(seconds: 1));
  });

  testWidgets('Back while it runs: it carries on, and leaves Needs you', (
    tester,
  ) async {
    final (harness, _) = await _openRequest(tester);
    await _execute(tester, harness, output: '');
    final shown = CommandRunsShown.of(harness.backend);
    expect(shown.shows(_key), isTrue);
    await tester.tap(find.bySemanticsLabel('Back').last);
    await pumpFrames(tester);
    await tester.pump(const Duration(seconds: 1));
    await pumpFrames(tester);
    expect(shown.shows(_key), isFalse);
    expect(find.byType(NeedsYouList), findsOneWidget);
  });

  testWidgets('refused, it waits as before, held no more', (tester) async {
    final (harness, _) = await _openRequest(tester);
    harness.backend.refuse = 'Kit is no longer in this Claktory.';
    await tester.tap(_inDock('Execute'));
    await pumpFrames(tester);
    expect(CommandRunsShown.of(harness.backend).shows(_key), isFalse);
    expect(_inDock('Execute'), findsOneWidget);
  });

  group('on a Mac', () {
    Future<Harness> mac(WidgetTester tester, {RemoteAccess? remote}) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final workspace = _workspace()
        ..agents.add(
          Agent(
            id: 'june',
            name: 'June',
            modelAvailable: true,
            waitingSeqs: [Int64(1)],
          ),
        );
      if (remote != null) workspace.remote = remote;
      final harness = Harness(workspace);
      harness.backend.entriesById
        ..['kit/4'] = _card()
        ..['june/1'] = Entry(
          seq: Int64(1),
          timestampMs: Int64(DateTime.now().millisecondsSinceEpoch - 3600000),
          askPerson: AskPerson(id: 'q1', title: 'Ship it tonight?'),
        );
      await harness.show(tester);
      await settle(tester);
      return harness;
    }

    Future<void> ran(WidgetTester tester, Harness harness) async {
      harness.backend.entriesById['kit/4'] = _card(
        state: AskPersonState.ASK_PERSON_STATE_ANSWERED,
        run: CommandRun(
          state: CommandRunState.COMMAND_RUN_STATE_EXITED,
          durationMs: Int64(4200),
          output: 'done\n',
        ),
      );
      final workspace = harness.backend.workspace.workspace.deepCopy();
      workspace.agents.first.waitingSeqs.clear();
      await harness.apply(tester, workspace);
      await settle(tester);
      await tester.pump(const Duration(seconds: 3));
      await settle(tester);
    }

    testWidgets('in focus mode it stays on the stage with its run; the '
        "foot's Done, or ⌘↩, goes on to the next", (tester) async {
      final harness = await mac(tester);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      Finder onStage(String text) => find.descendant(
        of: find.byType(FocusStage),
        matching: find.textContaining(text, findRichText: true),
      );
      // The newest first.
      expect(onStage("Run this command on Matt's Mac Studio?"), findsWidgets);
      // Past the moment a new card takes nothing.
      await tester.pump(const Duration(seconds: 2));
      await settle(tester);
      await tester.tap(onStage('Execute').last);
      await settle(tester);
      expect(harness.last.answerAsk.confirmed, isTrue);
      await ran(tester, harness);

      final foot = find.byKey(const ValueKey('focus-ended'));
      expect(onStage('Finished · 4.2s'), findsOneWidget);
      expect(
        find.descendant(
          of: foot,
          matching: find.text('Kit sees what it printed.'),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(of: foot, matching: find.text('Done')),
        findsOneWidget,
      );
      expect(
        find.descendant(of: foot, matching: find.text('Next')),
        findsNothing,
      );
      expect(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.text('Done'),
        ),
        findsOneWidget,
        reason: "the card draws none of its own on the stage",
      );

      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      expect(CommandRunsShown.of(harness.backend).shows(_key), isFalse);
      expect(onStage('Ship it tonight?'), findsWidgets);
    });

    testWidgets('in focus mode it stays when the Claktory says it no longer '
        "waits before the card's next frame; the foot follows its run", (
      tester,
    ) async {
      final harness = await mac(tester);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      await tester.pump(const Duration(seconds: 2));
      await settle(tester);
      Finder onStage(String text) => find.descendant(
        of: find.byType(FocusStage),
        matching: find.textContaining(text, findRichText: true),
      );
      harness.backend.entriesById['kit/4'] = _card(
        state: AskPersonState.ASK_PERSON_STATE_ANSWERED,
        run: CommandRun(
          state: CommandRunState.COMMAND_RUN_STATE_RUNNING,
          startedMs: Int64(DateTime.now().millisecondsSinceEpoch),
        ),
      );
      await tester.tap(onStage('Execute').last);
      for (var i = 0; i < 20 && !harness.backend.sent.any(_answered); i++) {
        await Future<void>.value();
      }
      expect(harness.last.answerAsk.confirmed, isTrue);
      final workspace = harness.backend.workspace.workspace.deepCopy();
      workspace.agents.first.waitingSeqs.clear();
      harness.backend.workspace.apply(workspace);
      await tester.pump();
      final foot = find.byKey(const ValueKey('focus-ended'));
      Finder inFoot(String text) =>
          find.descendant(of: foot, matching: find.text(text)).hitTestable();
      expect(onStage("Run this command on Matt's Mac Studio?"), findsWidgets);
      expect(inFoot('Next'), findsNothing);
      await settle(tester);
      expect(onStage("Run this command on Matt's Mac Studio?"), findsWidgets);
      expect(
        inFoot('Kit sees what it prints. It keeps running if you leave.'),
        findsOneWidget,
      );
      expect(inFoot('Done'), findsOneWidget);

      harness.backend.entriesById['kit/4'] = _card(
        state: AskPersonState.ASK_PERSON_STATE_ANSWERED,
        run: CommandRun(
          state: CommandRunState.COMMAND_RUN_STATE_EXITED,
          durationMs: Int64(4200),
          output: 'done\n',
        ),
      );
      await tester.pump(commandRunFetchEvery);
      await settle(tester);
      expect(onStage('Finished · 4.2s'), findsOneWidget);
      expect(inFoot('Kit sees what it printed.'), findsOneWidget);
    });

    testWidgets('in focus mode, while its Claktory holds the Execute for '
        'Undo, the foot offers nothing: no Execute that would move on', (
      tester,
    ) async {
      final harness = await mac(tester);
      harness.backend.heldAs = (message) => message.hasAnswerAsk()
          ? AnswerHeld(
              id: 'h1',
              deliverAtMs: Int64(
                DateTime.now()
                    .add(const Duration(seconds: 6))
                    .millisecondsSinceEpoch,
              ),
            )
          : null;
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      await tester.pump(const Duration(seconds: 2));
      await settle(tester);
      Finder onStage(String text) => find.descendant(
        of: find.byType(FocusStage),
        matching: find.textContaining(text, findRichText: true),
      );
      await tester.tap(onStage('Execute').last);
      for (var i = 0; i < 20 && !harness.backend.sent.any(_answered); i++) {
        await Future<void>.value();
      }
      // Held: no longer waiting, its card still pending.
      final workspace = harness.backend.workspace.workspace.deepCopy();
      workspace.agents.first.waitingSeqs.clear();
      harness.backend.workspace.apply(workspace);
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));
      final foot = find.byKey(const ValueKey('focus-ended'));
      Finder inFoot(String text) =>
          find.descendant(of: foot, matching: find.text(text)).hitTestable();
      expect(inFoot('Execute'), findsNothing);
      expect(inFoot('Next'), findsNothing);
      expect(onStage("Run this command on Matt's Mac Studio?"), findsWidgets);
      await tester.pump(const Duration(seconds: 6));
      await settle(tester);
    });

    testWidgets('it says it runs elsewhere only for an agent placed on '
        'another computer', (tester) async {
      final harness = await mac(
        tester,
        remote: RemoteAccess(machine: "Matt's Mac Studio"),
      );
      harness.backend.entriesById['kit/4'] = _card(machine: 'build-box');
      harness.page.value = AppPage.inbox;
      await settle(tester);
      final list = find.byType(NeedsYouList);
      await tester.tap(find.descendant(of: list, matching: find.text('Kit')));
      await settle(tester);
      expect(
        find.descendant(
          of: list,
          matching: find.text('Run this command on build-box?'),
        ),
        findsOneWidget,
      );
      expect(find.textContaining('It runs there, not on this'), findsOneWidget);
    });

    testWidgets("one on this Claktory's computer says nothing more", (
      tester,
    ) async {
      final harness = await mac(
        tester,
        remote: RemoteAccess(machine: "Matt's Mac Studio"),
      );
      harness.page.value = AppPage.inbox;
      await settle(tester);
      final list = find.byType(NeedsYouList);
      await tester.tap(find.descendant(of: list, matching: find.text('Kit')));
      await settle(tester);
      expect(
        find.descendant(
          of: list,
          matching: find.text("Run this command on Matt's Mac Studio?"),
        ),
        findsOneWidget,
      );
      expect(find.textContaining('It runs there, not on this'), findsNothing);
    });

    testWidgets('in the Needs you list it stays open with its run and Done; '
        'Done takes it out of the list', (tester) async {
      final harness = await mac(tester);
      harness.page.value = AppPage.inbox;
      await settle(tester);
      final list = find.byType(NeedsYouList);
      await tester.tap(find.descendant(of: list, matching: find.text('Kit')));
      await settle(tester);
      final execute = find.descendant(of: list, matching: find.text('Execute'));
      await tester.ensureVisible(execute);
      await settle(tester);
      await tester.tap(execute);
      await settle(tester);
      expect(CommandRunsShown.of(harness.backend).shows(_key), isTrue);
      await ran(tester, harness);
      expect(
        find.descendant(
          of: list,
          matching: find.text('Finished · 4.2s', findRichText: true),
        ),
        findsOneWidget,
      );
      await tester.tap(find.descendant(of: list, matching: find.text('Done')));
      await settle(tester);
      expect(CommandRunsShown.of(harness.backend).shows(_key), isFalse);
      expect(_row(list, 'Kit'), findsNothing);
      expect(_row(list, 'June'), findsOneWidget);
    });

    testWidgets('leaving the Needs you list lets go of a run shown there', (
      tester,
    ) async {
      final harness = await mac(tester);
      harness.page.value = AppPage.inbox;
      await settle(tester);
      final list = find.byType(NeedsYouList);
      await tester.tap(find.descendant(of: list, matching: find.text('Kit')));
      await settle(tester);
      final execute = find.descendant(of: list, matching: find.text('Execute'));
      await tester.ensureVisible(execute);
      await settle(tester);
      await tester.tap(execute);
      await settle(tester);
      await ran(tester, harness);
      expect(_row(list, 'Kit'), findsOneWidget);
      harness.page.value = AppPage.agent;
      await settle(tester);
      expect(CommandRunsShown.of(harness.backend).shows(_key), isFalse);
    });
  });
}

Finder _row(Finder list, String name) => find.descendant(
  of: list,
  matching: find.byWidgetPredicate(
    (widget) => widget is NameRoleLine && widget.name == name,
  ),
);
