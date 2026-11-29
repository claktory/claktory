// An iPad's PDF or picture of an agent working on another computer: read
// there (ReadFile.computer_id), none of it kept with the files this device
// keeps, and only read, since its ink would have nowhere to be kept: the
// host draws nothing and asks for no ink, and a picture offers no Draw. The
// same path of an agent on this Claktory's own computer draws as before.
import 'dart:io';

import 'package:factory_app/files_on.dart';
import 'package:factory_app/ipad/workbench.dart';
import 'package:factory_app/panes.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/viewers/file_cache.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart' show Harness;
import '../panes_test.dart' show leaf, row, snapshot, split;
import '../viewers_test.dart' show png;
import 'as_ipad.dart';
import 'document_native.dart';

/// Outside the project's own folders: on the computer the agent works on.
const _paper = '/home/mei/work/paper.pdf';
const _photo = '/home/mei/work/curlew.png';

Workspace _workspace(String computer, ViewNode pane) {
  final workspace = snapshot(
    layout: split('s1', row, [leaf('chat', 'chat'), pane]),
  );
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

/// The agent's panes on an iPad, as its view lays them out: its paths on
/// the computer it works on.
Future<Harness> _show(WidgetTester tester, Workspace workspace) async {
  final harness = Harness(workspace);
  final photo = await png(tester, 400, 200);
  harness.backend
    ..files[_paper] = (documentPdf()..path = _paper)
    ..files[_photo] = FileContent(
      path: _photo,
      mime: 'image/png',
      size: Int64(photo.length),
      data: photo,
      sha256: 'photo',
    );
  final focus = WorkbenchFocus();
  addTearDown(focus.dispose);
  await harness.show(
    tester,
    size: const Size(1366, 1024),
    home: WorkbenchScope(
      focus: focus,
      child: Builder(
        builder: (context) {
          final store = AppScope.of(context).workspace;
          return ListenableBuilder(
            listenable: store,
            builder: (context, _) => FilesOn.agent(
              store.selectedAgent,
              child: Workbench(
                rail: const SizedBox(width: 40),
                sidebar: (width) => SizedBox(width: width),
                sidebarWidth: 248,
                agent: store.selectedAgent,
                content: PaneLayout(
                  agent: store.selectedAgent!,
                  chat: const SizedBox.expand(),
                ),
              ),
            ),
          );
        },
      ),
    ),
  );
  await _working(tester);
  return harness;
}

/// Real work on the disk, between frames.
Future<void> _working(WidgetTester tester) async {
  for (var i = 0; i < 30; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 30)),
    );
    await tester.pump();
  }
}

List<ReadFile> _reads(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasReadFile()) message.readFile,
];

void main() {
  late Directory folder;

  setUp(() {
    folder = Directory.systemTemp.createTempSync('remote-ipad-pdf');
    keepsFilesOf = (_) => true;
    fileCacheFolder = () async => folder.path;
  });

  tearDown(() {
    keepsFilesOf = (backend) => backend.target != null;
    FileCache.forgetAllInMemory();
    folder.deleteSync(recursive: true);
  });

  testWidgets('a PDF on another computer is read there, kept nowhere this '
      'device keeps files, and only read', (tester) async {
    asIPad();
    final native = DocumentNative();
    final harness = await _show(
      tester,
      _workspace('c1', leaf('paper', 'pdf', _paper)),
    );
    final reads = _reads(harness);
    expect(reads, isNotEmpty);
    expect(reads.map((read) => read.computerId).toSet(), {'c1'});
    expect(native.created.single['drawing_policy'], 'none');
    expect(native.ink.saves, isEmpty);
    expect(
      native.calls.where((call) => call.method == 'loadDrawing'),
      isEmpty,
      reason: 'no ink is asked for',
    );
    expect(folder.listSync(recursive: true).whereType<File>(), isEmpty);
  });

  testWidgets("the same PDF of an agent on this Claktory's own computer is "
      'read here, kept, and drawn on', (tester) async {
    asIPad();
    final native = DocumentNative();
    final harness = await _show(
      tester,
      _workspace('', leaf('paper', 'pdf', _paper)),
    );
    expect(_reads(harness).map((read) => read.computerId).toSet(), {''});
    expect(native.created.single['drawing_policy'], isNot('none'));
    expect(folder.listSync(recursive: true).whereType<File>(), isNotEmpty);
  });

  testWidgets('a picture on another computer offers no Draw', (tester) async {
    asIPad();
    DocumentNative();
    await _show(tester, _workspace('c1', leaf('photo', 'image', _photo)));
    expect(find.text('Draw'), findsNothing);
  });

  testWidgets("a picture of an agent on this Claktory's own computer offers "
      'Draw', (tester) async {
    asIPad();
    DocumentNative();
    await _show(tester, _workspace('', leaf('photo', 'image', _photo)));
    expect(find.text('Draw'), findsOneWidget);
  });
}
