// The files of an agent on another computer: its viewers read them there
// (ReadFile.computer_id), keep no copy on this device, and offer neither
// Share…, Download nor comments, which all work on this Claktory's own
// files. A home agent's files are read here as before.
import 'dart:convert';
import 'dart:io';

import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:factory_app/viewers/file_cache.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart' show LogicalKeyboardKey;
import 'package:flutter/widgets.dart' show Size;
import 'package:flutter_test/flutter_test.dart';

import 'files_test.dart' as files;
import 'harness.dart';
import 'panes_test.dart' show beside, glyphButton, snapshot;

const _notes = '/srv/factory/notes.md';

FileContent _text(String body) => FileContent(
  path: _notes,
  mime: 'text/markdown',
  size: Int64(utf8.encode(body).length),
  data: utf8.encode(body),
  sha256: 'v1',
);

/// Builder, with [path] open beside its conversation, on [computer]
/// (empty: this Claktory's own).
Workspace _workspace(String computer, {String path = _notes}) {
  final workspace = snapshot(layout: beside('text', path));
  workspace.agents.firstWhere((agent) => agent.id == 'a1').computerId =
      computer;
  workspace.computers.add(
    Computer(
      id: 'c1',
      name: 'Build box',
      state: ComputerState.COMPUTER_STATE_CONNECTED,
    ),
  );
  return workspace;
}

Future<Harness> _show(WidgetTester tester, String computer) async {
  final harness = Harness(_workspace(computer));
  harness.backend.files[_notes] = _text('# Notes\n\nShip it.\n');
  await harness.show(tester);
  await _working(tester);
  return harness;
}

/// Lets the disk work, then the frames.
Future<void> _working(WidgetTester tester) async {
  for (var i = 0; i < 20; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 20)),
    );
    await tester.pump();
  }
}

List<ReadFile> _reads(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasReadFile()) message.readFile,
];

bool _listedThreads(Harness harness) =>
    harness.backend.sent.any((message) => message.hasListThreads());

/// On a Mac, where Download shows beside Share….
final _mac = TargetPlatformVariant.only(TargetPlatform.macOS);

void main() {
  testWidgets('an agent on another computer has its file read there, '
      'with no Share…, Download or comments', (tester) async {
    final harness = await _show(tester, 'c1');
    expect(find.textContaining('Ship it.'), findsOneWidget);
    final reads = _reads(harness);
    expect(reads, isNotEmpty);
    expect(reads.map((read) => read.computerId).toSet(), {'c1'});
    expect(glyphButton('Share…'), findsNothing);
    expect(glyphButton('Download'), findsNothing);
    expect(_listedThreads(harness), isFalse);
  }, variant: _mac);

  testWidgets("an agent on this Claktory's own computer has its file read "
      'here, with Share…, Download and comments', (tester) async {
    final harness = await _show(tester, '');
    expect(find.textContaining('Ship it.'), findsOneWidget);
    expect(_reads(harness).map((read) => read.computerId).toSet(), {''});
    expect(glyphButton('Share…'), findsOneWidget);
    expect(glyphButton('Download'), findsOneWidget);
    expect(_listedThreads(harness), isTrue);
  }, variant: _mac);

  testWidgets('placed on another computer, the same path is read there '
      'again', (tester) async {
    final harness = await _show(tester, '');
    final before = harness.backend.sent.length;
    await harness.apply(tester, _workspace('c1'));
    await _working(tester);
    final again = [
      for (final message in harness.backend.sent.skip(before))
        if (message.hasReadFile()) message.readFile,
    ];
    expect(again, isNotEmpty);
    expect(again.every((read) => read.computerId == 'c1'), isTrue);
  }, variant: _mac);

  testWidgets("a file of the project's own folder, opened beside an agent on "
      'another computer, is read here', (tester) async {
    const readme = '/w/README.md';
    final harness = Harness(_workspace('c1', path: readme));
    harness.backend.files[readme] = FileContent(
      path: readme,
      mime: 'text/markdown',
      size: Int64(9),
      data: utf8.encode('# Readme\n'),
    );
    await harness.show(tester);
    await _working(tester);
    expect(find.textContaining('Readme'), findsWidgets);
    expect(_reads(harness).map((read) => read.computerId).toSet(), {''});
    expect(glyphButton('Share…'), findsOneWidget);
  }, variant: _mac);

  testWidgets("an agent's checkout on another computer, in the project's "
      'Files: it says where, and its files are read there, beside any '
      'agent', (tester) async {
    const checkout = '/home/mei/.claktory-worker/trees/a3';
    final workspace = files.snapshot(layout: files.withFilesOf('p1'))
      ..computers.add(
        Computer(
          id: 'c1',
          name: 'Build box',
          state: ComputerState.COMPUTER_STATE_CONNECTED,
        ),
      )
      ..agents.add(
        Agent(
          id: 'a3',
          projectId: 'p1',
          name: 'Mei',
          computerId: 'c1',
          modelAvailable: true,
        ),
      );
    final explorer = files.tree()
      ..folders.add(
        ExplorerRoot(
          agentId: 'a3',
          branch: 'factory/a3',
          computerId: 'c1',
          path: checkout,
          entries: [FileEntry(path: 'plan.md', name: 'plan.md')],
        ),
      );
    final harness = await files.showFiles(
      tester,
      workspace: workspace,
      explorers: [explorer],
    );
    harness.backend.files['$checkout/plan.md'] = FileContent(
      path: '$checkout/plan.md',
      mime: 'text/markdown',
      size: Int64(7),
      data: utf8.encode('# Plan\n'),
    );
    expect(find.text("Mei's checkout"), findsOneWidget);
    expect(
      find.text('factory/a3 · on Build box · ~/.claktory-worker/trees/a3'),
      findsOneWidget,
    );
    harness.backend.appliesLayouts = true;
    await tester.tap(files.inFiles('plan.md'));
    await _working(tester);
    expect(
      harness.backend.sent.lastWhere((m) => m.hasSetLayout()).setLayout.agentId,
      'a1',
    );
    final reads = _reads(harness)
        .where((read) => read.path == '$checkout/plan.md')
        .toList();
    expect(reads, isNotEmpty);
    expect(reads.every((read) => read.computerId == 'c1'), isTrue);
  }, variant: _mac);

  const report = '/home/mei/.claktory-worker/agents/a1/report.md';

  /// Builder, on c1, asking for [report] to be reviewed.
  Future<Harness> showReview(WidgetTester tester) async {
    final workspace = snapshot()
      ..computers.add(
        Computer(
          id: 'c1',
          name: 'Build box',
          state: ComputerState.COMPUTER_STATE_CONNECTED,
        ),
      );
    workspace.agents.firstWhere((agent) => agent.id == 'a1')
      ..computerId = 'c1'
      ..waitingSeqs.add(Int64(7));
    final harness = Harness(workspace);
    harness.backend.appliesLayouts = true;
    harness.backend.files[report] = FileContent(
      path: report,
      mime: 'text/markdown',
      size: Int64(9),
      data: utf8.encode('# Report\n'),
    );
    harness.backend.entriesById['a1/7'] = Entry(
      seq: Int64(7),
      timestampMs: Int64(1007),
      askPerson: AskPerson(
        id: 'ask7',
        title: 'Review the report',
        reviewPath: report,
        state: AskPersonState.ASK_PERSON_STATE_PENDING,
      ),
    );
    await harness.show(tester, size: const Size(1440, 900));
    return harness;
  }

  void readThere(Harness harness) {
    final reads = _reads(harness).where((read) => read.path == report);
    expect(reads, isNotEmpty);
    expect(reads.map((read) => read.computerId).toSet(), {'c1'});
  }

  testWidgets("a review's file from an agent on another computer opens "
      'there from Needs you', (tester) async {
    final harness = await showReview(tester);
    harness.page.value = AppPage.inbox;
    await _working(tester);
    await tester.tap(find.widgetWithText(Button, 'Review'));
    await _working(tester);
    readThere(harness);
    expect(find.textContaining('Report'), findsWidgets);
  }, variant: _mac);

  testWidgets("a review's file from an agent on another computer shows on "
      "focus mode's stage, read there", (tester) async {
    final harness = await showReview(tester);
    await _working(tester);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await _working(tester);
    expect(find.text('Review the report'), findsWidgets);
    readThere(harness);
    expect(find.textContaining('Report'), findsWidgets);
  }, variant: _mac);

  group('kept on this device', () {
    late Directory folder;
    setUp(() {
      folder = Directory.systemTemp.createTempSync('remote-files');
      keepsFilesOf = (_) => true;
      fileCacheFolder = () async => folder.path;
    });
    tearDown(() {
      keepsFilesOf = (backend) => backend.target != null;
      FileCache.forgetAllInMemory();
      folder.deleteSync(recursive: true);
    });

    testWidgets("another computer's file isn't kept: opened again, it's "
        'read whole again', (tester) async {
      final harness = await _show(tester, 'c1');
      await harness.apply(tester, snapshot());
      await _working(tester);
      final before = harness.backend.sent.length;
      await harness.apply(tester, _workspace('c1'));
      await _working(tester);
      expect(find.textContaining('Ship it.'), findsOneWidget);
      final again = [
        for (final message in harness.backend.sent.skip(before))
          if (message.hasReadFile()) message.readFile,
      ];
      expect(again, isNotEmpty);
      expect(again.every((read) => read.unlessSha256.isEmpty), isTrue);
      expect(folder.listSync(recursive: true).whereType<File>(), isEmpty);
    }, variant: _mac);
  });
}
