// A link button an iPad can drag out (LinkDrag): the native side is told
// where it is as it moves (a scroll), and nothing while it's covered, gone
// or not a web address; a tap still opens it; anywhere but an iPad
// nothing's told at all. A file's tile (FileDrag) is told by its path, and
// the file is fetched only once a drop asks for it, with how much has
// come, into a folder of its own; cancelled, nothing of it stays.
import 'dart:async';
import 'dart:io';

import 'package:factory_app/ipad/link_drag.dart';
import 'package:factory_app/mobile/device.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/share_files.dart' show debugSharesFolder;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import 'as_ipad.dart';

/// What the native side was told last, and how often.
class _Native {
  List<Map<Object?, Object?>> links = const [];
  var told = 0;
  final progress = <(int, int)>[];
}

_Native _listen(WidgetTester tester) {
  final native = _Native();
  final messenger = tester.binding.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(LinkDrags.channel, (call) async {
    if (call.method == 'fetchProgress') {
      final arguments = call.arguments as Map;
      native.progress.add((
        arguments['received'] as int,
        arguments['size'] as int,
      ));
    }
    if (call.method == 'setLinks') {
      native
        ..links = [
          for (final link in call.arguments as List)
            link as Map<Object?, Object?>,
        ]
        ..told += 1;
    }
    return null;
  });
  addTearDown(
    () => messenger.setMockMethodCallHandler(LinkDrags.channel, null),
  );
  return native;
}

Widget _button(String url, {VoidCallback? onTap}) => LinkDrag(
  url: Uri.parse(url),
  label: 'Open example.com',
  child: GestureDetector(
    behavior: HitTestBehavior.opaque,
    onTap: onTap,
    child: const SizedBox(width: 200, height: 44),
  ),
);

Future<void> _show(WidgetTester tester, Widget child) async {
  tester.view
    ..physicalSize = const Size(800, 600)
    ..devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    Directionality(textDirection: TextDirection.ltr, child: child),
  );
  await tester.pump();
  // Past the native side's pace, so the last move is told.
  await tester.pump(const Duration(milliseconds: 150));
}

void main() {
  setUp(LinkDrags.instance.reset);

  testWidgets('on an iPad, the button\'s place and address are told; a '
      'tap still reaches it', (tester) async {
    asIPad();
    final native = _listen(tester);
    var tapped = 0;
    await _show(
      tester,
      Align(
        alignment: Alignment.topLeft,
        child: Padding(
          padding: const EdgeInsets.only(left: 30, top: 40),
          child: _button('https://example.com/docs', onTap: () => tapped++),
        ),
      ),
    );
    expect(native.links, hasLength(1));
    final link = native.links.single;
    expect(link['url'], 'https://example.com/docs');
    expect(link['label'], 'Open example.com');
    expect(
      Rect.fromLTWH(
        link['x']! as double,
        link['y']! as double,
        link['w']! as double,
        link['h']! as double,
      ),
      const Rect.fromLTWH(30, 40, 200, 44),
    );
    await tester.tap(find.byType(LinkDrag));
    await tester.pump(const Duration(milliseconds: 150));
    expect(tapped, 1);
  });

  testWidgets('scrolled, it\'s told where it went; scrolled out of sight, '
      'nothing', (tester) async {
    asIPad();
    final native = _listen(tester);
    final scroll = ScrollController();
    addTearDown(scroll.dispose);
    await _show(
      tester,
      SizedBox(
        height: 300,
        child: ListView(
          controller: scroll,
          children: [
            const SizedBox(height: 100),
            _button('https://example.com'),
            const SizedBox(height: 2000),
          ],
        ),
      ),
    );
    expect(native.links.single['y'], 100.0);
    scroll.jumpTo(60);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 150));
    expect(native.links.single['y'], 40.0);
    scroll.jumpTo(400);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 150));
    expect(native.links, isEmpty);
  });

  testWidgets('covered by something over it, it can\'t be lifted', (
    tester,
  ) async {
    asIPad();
    final native = _listen(tester);
    await _show(
      tester,
      Stack(
        children: [
          Align(
            alignment: Alignment.topLeft,
            child: _button('https://example.com'),
          ),
          // A popover over the card.
          Positioned.fill(
            child: GestureDetector(behavior: HitTestBehavior.opaque),
          ),
        ],
      ),
    );
    expect(native.links, isEmpty);
  });

  testWidgets('gone, the native side hears it\'s gone', (tester) async {
    asIPad();
    final native = _listen(tester);
    await _show(tester, Center(child: _button('https://example.com')));
    expect(native.links, hasLength(1));
    await _show(tester, const SizedBox());
    expect(native.links, isEmpty);
  });

  testWidgets('only the web\'s addresses can be lifted', (tester) async {
    asIPad();
    final native = _listen(tester);
    await _show(
      tester,
      Column(
        children: [
          _button('file:///Users/me/notes.txt'),
          _button('claktory://add?code=abc'),
        ],
      ),
    );
    expect(native.told, 0);
  });

  for (final (name, platform, idiom) in [
    ('an iPhone', TargetPlatform.iOS, Idiom.phone),
    ('a Mac', TargetPlatform.macOS, Idiom.other),
    ('Android', TargetPlatform.android, Idiom.pad),
  ]) {
    testWidgets('on $name nothing is told', (tester) async {
      debugDefaultTargetPlatformOverride = platform;
      debugDeviceCapabilities = DeviceCapabilities(idiom: idiom);
      addTearDown(() {
        debugDefaultTargetPlatformOverride = null;
        debugDeviceCapabilities = null;
      });
      final native = _listen(tester);
      await _show(tester, Center(child: _button('https://example.com')));
      expect(native.told, 0);
    });
  }

  testWidgets("a request's step with a web address can be dragged out", (
    tester,
  ) async {
    asIPad();
    final native = _listen(tester);
    final harness = Harness(
      Workspace(
        projects: [Project(id: 'p1', name: 'Factory', path: '/f')],
        agents: [
          Agent(
            id: 'june',
            name: 'June',
            projectId: 'p1',
            modelAvailable: true,
            status: AgentStatus.AGENT_STATUS_IDLE,
            waitingSeqs: [Int64(7)],
          ),
        ],
        selectedAgentId: 'june',
      ),
    );
    harness.backend.transcript.load(
      Transcript(
        agentId: 'june',
        entries: [
          Entry(
            seq: Int64(7),
            timestampMs: Int64(900),
            askPerson: AskPerson(
              id: 'ask7',
              title: 'Turn on analytics',
              state: AskPersonState.ASK_PERSON_STATE_PENDING,
              revision: 1,
              steps: [
                AskStep(text: 'Open https://analytics.google.com/web'),
                AskStep(text: 'Choose Admin'),
              ],
            ),
          ),
        ],
      ),
    );
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);
    expect(native.links, hasLength(1));
    expect(native.links.single['url'], 'https://analytics.google.com/web');
    expect(native.links.single['label'], 'Open analytics.google.com');
  });

  group('a file', () {
    const path = '/Users/me/bakery/menu.md';
    late Directory shares;
    setUp(() {
      shares = Directory.systemTemp.createTempSync('drag-test-');
      debugSharesFolder = shares;
    });
    tearDown(() {
      debugSharesFolder = null;
      if (shares.existsSync()) shares.deleteSync(recursive: true);
    });

    Future<Harness> showFile(
      WidgetTester tester, {
      VoidCallback? onLongPress,
      String computerId = '',
    }) async {
      asIPad();
      final harness = Harness(Workspace());
      harness.backend.files[path] = FileContent(
        path: path,
        mime: 'text/markdown',
        size: Int64(6),
        data: '# Menu'.codeUnits,
        sha256: 'v1',
      );
      await harness.show(
        tester,
        size: const Size(800, 600),
        home: Align(
          alignment: Alignment.topLeft,
          child: FileDrag(
            path: path,
            computerId: computerId,
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onLongPress: onLongPress,
              child: const SizedBox(width: 300, height: 56),
            ),
          ),
        ),
      );
      await tester.pump(const Duration(milliseconds: 150));
      return harness;
    }

    /// What the app answers the native side's [method], once it has.
    Future<Object?> send(String method, Object arguments) {
      const codec = StandardMethodCodec();
      final reply = Completer<ByteData?>();
      unawaited(
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .handlePlatformMessage(
              LinkDrags.channel.name,
              codec.encodeMethodCall(MethodCall(method, arguments)),
              reply.complete,
            ),
      );
      return reply.future.then(
        (data) => data == null ? null : codec.decodeEnvelope(data),
      );
    }

    /// Lets the disk and the reads work until [done].
    Future<void> work(WidgetTester tester, bool Function() done) async {
      for (var i = 0; i < 200 && !done(); i++) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 20)),
        );
        await tester.pump(const Duration(milliseconds: 20));
      }
      expect(done(), isTrue, reason: 'It never came to that.');
    }

    /// [future]'s value or error, once it's come.
    Future<Object?> settled(WidgetTester tester, Future<Object?> future) async {
      Object? value;
      Object? error;
      var done = false;
      unawaited(
        future
            .then((v) => value = v, onError: (Object e) => error = e)
            .whenComplete(() => done = true),
      );
      await work(tester, () => done);
      if (error != null) throw error!;
      return value;
    }

    Iterable<ReadFile> reads(Harness harness) => harness.backend.sent
        .where((message) => message.hasReadFile())
        .map((message) => message.readFile);

    testWidgets("it's told by its path and name; nothing's fetched until a "
        'drop asks, then the whole file, with how much has come', (
      tester,
    ) async {
      final native = _listen(tester);
      final harness = await showFile(tester);
      expect(native.links.single['path'], path);
      expect(native.links.single['label'], 'menu.md');
      expect(native.links.single.containsKey('url'), isFalse);
      expect(reads(harness), isEmpty);
      final local = await settled(
        tester,
        send('fetchFile', {'ticket': 1, 'path': path}),
      );
      expect(reads(harness), isNotEmpty);
      final file = File(local! as String);
      expect(file.readAsStringSync(), '# Menu');
      expect(file.parent.parent.path, shares.path);
      expect(native.progress.last, (6, 6));
    });

    testWidgets("another computer's file is read from that computer", (
      tester,
    ) async {
      _listen(tester);
      final harness = await showFile(tester, computerId: 'mini');
      await settled(tester, send('fetchFile', {'ticket': 4, 'path': path}));
      expect(reads(harness), isNotEmpty);
      expect(reads(harness).map((read) => read.computerId).toSet(), {'mini'});
    });

    testWidgets('a drop cancelled while it comes leaves nothing behind', (
      tester,
    ) async {
      _listen(tester);
      final harness = await showFile(tester);
      final held = Completer<void>();
      harness.backend.holdRead = (_) => held.future;
      final fetched = send('fetchFile', {'ticket': 2, 'path': path});
      await work(tester, () => reads(harness).isNotEmpty);
      await settled(tester, send('cancelFetch', 2));
      held.complete();
      await expectLater(
        settled(tester, fetched),
        throwsA(
          isA<PlatformException>().having((e) => e.code, 'code', 'cancelled'),
        ),
      );
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 100)),
      );
      expect(shares.listSync(), isEmpty);
    });

    testWidgets("a file no longer shown can't be fetched", (tester) async {
      _listen(tester);
      await showFile(tester);
      await expectLater(
        settled(
          tester,
          send('fetchFile', {'ticket': 3, 'path': '/elsewhere.md'}),
        ),
        throwsA(isA<PlatformException>().having((e) => e.code, 'code', 'gone')),
      );
    });

    testWidgets("a hold still reaches the tile's own long press: the lift "
        "is the system's, outside Flutter's gestures", (tester) async {
      final native = _listen(tester);
      var held = 0;
      await showFile(tester, onLongPress: () => held++);
      expect(native.links, hasLength(1));
      await tester.longPress(find.byType(FileDrag));
      await tester.pump(const Duration(milliseconds: 150));
      expect(held, 1);
    });
  });
}
