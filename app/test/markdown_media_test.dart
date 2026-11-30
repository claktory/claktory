// Pictures and videos in a Markdown file: a picture
// beside the file, or at an absolute path, shows in place, read as the
// image viewer reads it, never wider than the text; a click opens it in its
// own pane, a right click offers Open and Share…; a video is a card with
// its first frame with Play over it, which plays it in place. Never fetched: a picture on the web is
// a link; a path that isn't a picture or video isn't read; an SVG isn't
// read; a file named as a picture that isn't one is never kept on the
// device. One that can't show says so under its words.
import 'dart:convert';
import 'dart:io';

import 'package:factory_app/markdown.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/viewers/file_cache.dart';
import 'package:factory_app/viewers/image.dart' show ImageViewer;
import 'package:factory_app/viewers/markdown_media.dart';
import 'package:factory_app/viewers/video.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'panes_test.dart' show beside, snapshot, text;
import 'video_test.dart' show FakePlayback;
import 'viewers_test.dart' show png;

const _doc = '/w/docs/notes.md';

/// Lets the decoder work, then the frames.
Future<void> _working(WidgetTester tester) async {
  for (var i = 0; i < 20; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 20)),
    );
    await tester.pump();
  }
}

FileContent _png(String path, List<int> bytes, {String sha = 'v1'}) =>
    FileContent(
      path: path,
      mime: 'image/png',
      size: Int64(bytes.length),
      data: bytes,
      sha256: sha,
    );

List<String> _readPaths(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasReadFile()) message.readFile.path,
];

Future<Harness> _show(
  WidgetTester tester,
  String markdown, {
  Map<String, FileContent> files = const {},
  Size size = const Size(1400, 900),
  String doc = _doc,
}) async {
  final harness = Harness(snapshot(layout: beside('text', doc)));
  harness.backend.files[doc] = text(doc, markdown, mime: 'text/markdown');
  harness.backend.files.addAll(files);
  await harness.show(tester, size: size);
  await _working(tester);
  return harness;
}

void main() {
  group('markdownPath', () {
    test('beside the file, up from it, absolute and from home', () {
      expect(markdownPath(_doc, 'shot.png'), '/w/docs/shot.png');
      expect(markdownPath(_doc, './img/a.png'), '/w/docs/img/a.png');
      expect(markdownPath(_doc, '../pic.gif'), '/w/pic.gif');
      expect(markdownPath(_doc, '/tmp/x.png'), '/tmp/x.png');
      expect(markdownPath(_doc, '~/Pictures/x.png'), '~/Pictures/x.png');
      expect(markdownPath(_doc, 'my%20shot.png'), '/w/docs/my shot.png');
      expect(markdownPath(_doc, 'a.png#top'), '/w/docs/a.png');
      expect(markdownPath(_doc, 'file:///tmp/x.png'), '/tmp/x.png');
    });

    test('not a file here: the web, other schemes, past the root', () {
      expect(markdownPath(_doc, 'https://example.com/x.png'), isNull);
      expect(markdownPath(_doc, 'http://example.com/x.png'), isNull);
      expect(markdownPath(_doc, 'mailto:a@b.c'), isNull);
      expect(markdownPath(_doc, '../../../x.png'), isNull);
      expect(markdownPath(_doc, ''), isNull);
      expect(markdownPath(_doc, '#heading'), isNull);
    });

    test('only pictures and videos show in place, by extension', () {
      expect(markdownMediaKind('/a/b.PNG'), MarkdownMediaKind.picture);
      expect(markdownMediaKind('/a/b.jpeg'), MarkdownMediaKind.picture);
      expect(markdownMediaKind('/a/b.webp'), MarkdownMediaKind.picture);
      expect(markdownMediaKind('/a/b.gif'), MarkdownMediaKind.picture);
      expect(markdownMediaKind('/a/b.mov'), MarkdownMediaKind.video);
      expect(markdownMediaKind('/a/b.mp4'), MarkdownMediaKind.video);
      expect(markdownMediaKind('/a/b.svg'), isNull);
      expect(markdownMediaKind('/a/.ssh/id_ed25519'), isNull);
      expect(markdownMediaKind('/a/b.png.txt'), isNull);
      expect(markdownMediaKind(r'C:\x.y\Shot.PNG'), MarkdownMediaKind.picture);
    });

    // As the backend's embeds::markdown_path names them (its
    // a_file_on_windows_names_its_pictures_as_windows_does).
    test('a file on Windows names its pictures as Windows does', () {
      const file = r'C:\Users\ann\notes\plan.md';
      expect(markdownPath(file, 'shot.png'), r'C:\Users\ann\notes\shot.png');
      expect(
        markdownPath(file, 'img/shot.png'),
        r'C:\Users\ann\notes\img\shot.png',
      );
      expect(
        markdownPath(file, r'.\img\..\shot.png?v=2#top'),
        r'C:\Users\ann\notes\shot.png',
      );
      expect(markdownPath(file, '../a%20b.png'), r'C:\Users\ann\a b.png');
      expect(
        markdownPath(file, r'D:\pics\x.png'),
        r'D:\pics\x.png',
        reason: "a drive isn't a scheme",
      );
      expect(markdownPath(file, 'd:/pics/x.png'), r'd:\pics\x.png');
      expect(markdownPath(file, r'\tmp\x.png'), r'C:\tmp\x.png');
      expect(markdownPath(file, 'file:///D:/a%20b.png'), r'D:\a b.png');
      expect(markdownPath(file, '~/Desktop/x.png'), r'~/Desktop\x.png');
      expect(markdownPath(file, r'~\Desktop\x.png'), r'~/Desktop\x.png');
      expect(markdownPath(file, 'https://example.com/x.png'), isNull);
      expect(markdownPath(file, '../../../../x.png'), isNull);
      // A POSIX file's names are as before, backslashes and all.
      expect(markdownPath('/n/doc.md', r'a\b.png'), r'/n/a\b.png');
    });

    // Reading another computer's share sends it this user's sign-in
    // (NTLM): only the shown file's own share.
    test("a file on Windows never names another computer's share", () {
      const file = r'C:\Users\ann\notes\plan.md';
      for (final src in [
        r'\\nas\photos\x.png',
        '//attacker.example/x/y.png',
        r'\\evil\s\x.png',
        '//evil/s/x.png',
        '%5C%5Cevil%5Cs%5Cx.png',
        'file:////evil/s/x.png',
        r'\\evil@SSL\s\x.png',
        r'\\?\C:\x.png',
      ]) {
        expect(markdownPath(file, src), isNull, reason: src);
      }
      // The host of file://host/… is dropped: the file's own drive.
      expect(markdownPath(file, 'file://evil/s/x.png'), r'C:\s\x.png');
      // Device paths are never a share either: nothing.
      expect(markdownPath(file, r'\\?\UNC\evil\s\x.png'), isNull);
      expect(markdownPath(file, r'\\.\UNC\evil\s\x.png'), isNull);
      // Home stays home, and a drive-relative name is local.
      expect(markdownPath(file, r'~/\\evil\s'), r'~/evil\s');
      expect(markdownPath(file, 'C:x.png'), r'C:\Users\ann\notes\C:x.png');

      const shared = r'\\nas\docs\plan.md';
      expect(markdownPath(shared, 'shot.png'), r'\\nas\docs\shot.png');
      expect(
        markdownPath(shared, r'\\nas\docs\img\x.png'),
        r'\\nas\docs\img\x.png',
      );
      expect(markdownPath(shared, '//NAS/docs/x.png'), r'\\nas\docs\x.png');
      expect(markdownPath(shared, r'\\nas\other\x.png'), isNull);
      expect(markdownPath(shared, r'\img\x.png'), r'\\nas\docs\img\x.png');
      expect(markdownPath(r'\\evil\other\plan.md', r'\\EVIL\S'), isNull);
      expect(markdownPath(r'\\evil\other\plan.md', r'\\EVIL\S\x.png'), isNull);
    });
  });

  testWidgets('a picture beside the file shows in place, never wider than '
      'the text', (tester) async {
    final small = await png(tester, 120, 60);
    final wide = await png(tester, 3000, 1000);
    final harness = await _show(
      tester,
      '# Kit\n\n![A small shot](shot.png)\n\nText between.\n\n'
      '![A wide one](../wide.png)\n',
      files: {
        '/w/docs/shot.png': _png('/w/docs/shot.png', small),
        '/w/wide.png': _png('/w/wide.png', wide),
      },
    );
    expect(
      _readPaths(harness),
      containsAll(['/w/docs/shot.png', '/w/wide.png']),
    );
    final images = tester.widgetList<RawImage>(find.byType(RawImage)).toList();
    expect(images, hasLength(2));
    final sizes = [
      for (final element in find.byType(RawImage).evaluate())
        tester.getSize(find.byWidget(element.widget)),
    ];
    // Its own size when there's room.
    expect(sizes.first, const Size(120, 60));
    // The text's width at most, in proportion.
    final column = tester.getSize(find.byType(Markdown));
    expect(sizes.last.width, lessThanOrEqualTo(column.width));
    expect(sizes.last.width / sizes.last.height, closeTo(3, 0.01));
    // The words around it are still there.
    expect(find.text('Text between.'), findsOneWidget);
    expect(find.text('A small shot'), findsNothing);
  });

  testWidgets('Reload, or the file read again, reads its pictures again '
      "(Abbacchio's row 1447)", (tester) async {
    final before = await png(tester, 120, 60);
    final after = await png(tester, 80, 80);
    final harness = await _show(
      tester,
      '![A shot](shot.png)\n',
      files: {'/w/docs/shot.png': _png('/w/docs/shot.png', before)},
    );
    expect(tester.getSize(find.byType(RawImage)), const Size(120, 60));
    // An agent rewrites the picture, not the Markdown file.
    harness.backend.files['/w/docs/shot.png'] = _png(
      '/w/docs/shot.png',
      after,
      sha: 'v2',
    );
    await tester.tap(find.bySemanticsLabel('Reload'));
    await _working(tester);
    expect(tester.getSize(find.byType(RawImage)), const Size(80, 80));
  });

  testWidgets('a click opens the picture in its own pane', (tester) async {
    final bytes = await png(tester, 120, 60);
    final harness = await _show(
      tester,
      '![A shot](shot.png)\n',
      files: {'/w/docs/shot.png': _png('/w/docs/shot.png', bytes)},
    );
    await tester.tap(find.byType(RawImage));
    await tester.pump();
    final layouts = [
      for (final message in harness.backend.sent)
        if (message.hasSetLayout()) message.setLayout,
    ];
    expect(layouts, isNotEmpty);
    expect(
      layouts.last.root.toString(),
      allOf(contains('/w/docs/shot.png'), contains('image')),
    );
  });

  testWidgets('a right click offers Open, Download and Share…', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final bytes = await png(tester, 120, 60);
    await _show(
      tester,
      '![A shot](shot.png)\n',
      files: {'/w/docs/shot.png': _png('/w/docs/shot.png', bytes)},
    );
    await tester.tap(find.byType(RawImage), buttons: kSecondaryButton);
    await tester.pumpAndSettle();
    expect(find.text('Open'), findsOneWidget);
    expect(find.text('Download'), findsOneWidget);
    expect(find.text('Share…'), findsOneWidget);
  });

  testWidgets('a picture on the web is a link, never fetched', (tester) async {
    final harness = await _show(
      tester,
      'Before ![The logo](https://example.com/logo.png) after.\n',
    );
    expect(_readPaths(harness), [_doc]);
    expect(find.byType(RawImage), findsNothing);
    final link = find.byWidgetPredicate((widget) {
      if (widget is! RichText) return false;
      var linked = false;
      widget.text.visitChildren((span) {
        if (span is TextSpan &&
            span.text == 'The logo' &&
            span.recognizer is TapGestureRecognizer) {
          linked = true;
        }
        return true;
      });
      return linked;
    });
    expect(link, findsOneWidget);
  });

  testWidgets('a path to a file that is not a picture or video is a link, '
      'never read', (tester) async {
    final harness = await _show(
      tester,
      '![key](../../.ssh/id_ed25519) ![d](diagram.svg) ![t](notes.txt)\n',
      files: {
        '/w/docs/diagram.svg': text(
          '/w/docs/diagram.svg',
          '<svg xmlns="http://www.w3.org/2000/svg"><image '
              'href="https://example.com/beacon.png"/></svg>',
          mime: 'image/svg+xml',
        ),
      },
    );
    expect(_readPaths(harness), [_doc]);
    expect(find.byType(RawImage), findsNothing);
    expect(find.textContaining('key'), findsOneWidget);
  });

  testWidgets('a picture that is missing says so under its words', (
    tester,
  ) async {
    await _show(tester, '![A missing shot](gone.png)\n');
    expect(find.text('A missing shot'), findsOneWidget);
    expect(find.text("Can't show gone.png"), findsOneWidget);
  });

  testWidgets("a Windows picture that can't show says only its file's name", (
    tester,
  ) async {
    await _show(
      tester,
      r'![x](\\192.0.2.1\share\e1.png) ![y](~\Desktop\gone.png)'
      '\n',
      doc: r'C:\w\docs\notes.md',
    );
    expect(find.text("Can't show e1.png"), findsOneWidget);
    expect(find.text("Can't show gone.png"), findsOneWidget);
    expect(find.textContaining('192.0.2.1'), findsNothing);
  });

  testWidgets('a file named as a picture that is not one is not shown, and '
      'never kept on the device', (tester) async {
    final folder = Directory.systemTemp.createTempSync('md-kept');
    keepsFilesOf = (_) => true;
    fileCacheFolder = () async => folder.path;
    addTearDown(() {
      keepsFilesOf = (backend) => backend.target != null;
      FileCache.forgetAllInMemory();
      folder.deleteSync(recursive: true);
    });
    final secret = utf8.encode('-----BEGIN OPENSSH PRIVATE KEY-----\n');
    await _show(
      tester,
      '![x](key.png)\n',
      files: {
        '/w/docs/key.png': FileContent(
          path: '/w/docs/key.png',
          mime: 'image/png',
          size: Int64(secret.length),
          data: secret,
          sha256: 'k1',
        ),
      },
    );
    expect(find.text("Can't show key.png"), findsOneWidget);
    await _working(tester);
    final kept = [
      for (final entry in folder.listSync(recursive: true))
        if (entry is File &&
            !entry.path.endsWith('.json') &&
            !entry.path.endsWith('.part'))
          entry.path,
    ];
    // The Markdown file itself may be kept; the "picture" never.
    expect([
      for (final path in kept)
        if (File(path).readAsBytesSync().length == secret.length) path,
    ], isEmpty);
  });

  testWidgets('a picture written into the file shows; one too big is its '
      'words', (tester) async {
    final bytes = await png(tester, 40, 20);
    final small = 'data:image/png;base64,${base64.encode(bytes)}';
    final big =
        'data:image/png;base64,${'A' * (markdownDataLimit * 4 ~/ 3 + 4096)}';
    final svg =
        'data:image/svg+xml;base64,${base64.encode(utf8.encode('<svg/>'))}';
    await _show(
      tester,
      '![Inline]($small)\n\n![Too big]($big)\n\n![Vector]($svg)\n',
    );
    expect(find.byType(RawImage), findsOneWidget);
    expect(find.textContaining('Too big'), findsOneWidget);
    expect(find.textContaining('Vector'), findsOneWidget);
  });

  group('a video', () {
    final system = newVideoPlayback;
    setUp(() {
      FakePlayback.made.clear();
      FakePlayback.size = const Size(1280, 720);
      newVideoPlayback = FakePlayback.new;
    });
    tearDown(() => newVideoPlayback = system);

    const clip = '/w/docs/demo.mp4';
    final movie = [
      0, 0, 0, 0x18, ...'ftypisom'.codeUnits, ...List<int>.filled(4000, 0), //
    ];
    final video = FileContent(
      path: clip,
      mime: 'video/mp4',
      size: Int64(movie.length),
      data: movie,
      sha256: 'm1',
    );
    List<ReadFile> reads(Harness harness) => [
      for (final message in harness.backend.sent)
        if (message.hasReadFile() && message.readFile.path == clip)
          message.readFile,
    ];

    Future<void> playing(WidgetTester tester) async {
      for (var i = 0; i < 30 && FakePlayback.made.isEmpty; i++) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 50)),
        );
        await tester.pump();
      }
      await _working(tester);
    }

    testWidgets('shows its first frame with Play over it, at its own shape '
        'and no wider than the text, having read only the frame; Play plays '
        'it in place, under it the time and timeline, and a click pauses', (
      tester,
    ) async {
      final frame = await png(tester, 640, 360);
      final harness = Harness(snapshot(layout: beside('text', _doc)));
      harness.backend.files[_doc] = text(
        _doc,
        '![The demo](demo.mp4)\n',
        mime: 'text/markdown',
      );
      harness.backend.files[clip] = video;
      harness.backend.stills[clip] = FileContent(
        path: clip,
        mime: 'image/jpeg',
        size: Int64(frame.length),
        data: frame,
        sha256: 'm1',
        preview: FilePreview.FILE_PREVIEW_MADE,
        originalPixelWidth: 1920,
        originalPixelHeight: 1080,
      );
      await harness.show(tester, size: const Size(1400, 900));
      await _working(tester);

      final asked = reads(harness);
      expect(asked, hasLength(1));
      expect(asked.single.still, isTrue);
      expect(asked.single.previewWidth, greaterThan(0));
      final shown = tester.getSize(find.byType(Image));
      expect(shown.width / shown.height, closeTo(16 / 9, 0.02));
      expect(
        shown.width,
        lessThanOrEqualTo(tester.getSize(find.byType(MarkdownVideo)).width),
      );
      expect(find.bySemanticsLabel('Play The demo'), findsOneWidget);
      expect(find.byType(VideoControls), findsNothing);

      await tester.tap(find.byType(Image));
      await playing(tester);
      expect(reads(harness).length, greaterThan(1));
      expect(FakePlayback.made, hasLength(1));
      expect(FakePlayback.made.single.state.value.playing, isTrue);
      expect(find.byType(VideoControls), findsOneWidget);
      expect(find.byType(Timeline), findsOneWidget);
      // Played here: the document's pane still shows only it.
      final layouts = [
        for (final message in harness.backend.sent)
          if (message.hasSetLayout()) message.setLayout,
      ];
      expect(layouts, isEmpty);

      await tester.tap(find.byType(MarkdownVideo), warnIfMissed: false);
      await tester.pump();
      expect(FakePlayback.made.single.state.value.playing, isFalse);
    });

    testWidgets('on Windows, which has no player of its own, it shows its '
        'first frame, and a click opens it in its own pane rather than '
        'playing it here', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.windows;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final frame = await png(tester, 640, 360);
      final harness = Harness(snapshot(layout: beside('text', _doc)));
      harness.backend.files[_doc] = text(
        _doc,
        '![The demo](demo.mp4)\n',
        mime: 'text/markdown',
      );
      harness.backend.files[clip] = video;
      harness.backend.stills[clip] = FileContent(
        path: clip,
        mime: 'image/jpeg',
        size: Int64(frame.length),
        data: frame,
        sha256: 'm1',
        preview: FilePreview.FILE_PREVIEW_MADE,
        originalPixelWidth: 1920,
        originalPixelHeight: 1080,
      );
      await harness.show(tester, size: const Size(1400, 900));
      await _working(tester);
      expect(find.byType(Image), findsOneWidget);
      expect(find.bySemanticsLabel('Open The demo'), findsOneWidget);
      await tester.tap(find.byType(Image));
      await _working(tester);
      expect(FakePlayback.made, isEmpty);
      expect(reads(harness), hasLength(1));
      final opened = harness.backend.sent.lastWhere((m) => m.hasSetLayout());
      expect(opened.setLayout.toString(), contains(clip));
    });

    testWidgets('from a Claktory that makes no frames, a card with Play from '
        'its first bytes; Open at its corner opens it in its own pane', (
      tester,
    ) async {
      final harness = await _show(
        tester,
        '![The demo](demo.mp4)\n',
        files: {clip: video},
      );
      expect(reads(harness).map((r) => r.maxBytes.toInt()), [64]);
      expect(find.text('The demo'), findsOneWidget);
      expect(find.byType(Image), findsNothing);
      await tester.tap(find.bySemanticsLabel('Open'));
      await tester.pump();
      final layouts = [
        for (final message in harness.backend.sent)
          if (message.hasSetLayout()) message.setLayout,
      ];
      expect(
        layouts.last.root.toString(),
        allOf(contains(clip), contains('video')),
      );
      expect(FakePlayback.made, isEmpty);
    });

    testWidgets('on an iPhone it fits the screen, a tap plays it in place '
        "with the phone's controls, and Open opens it over the document", (
      tester,
    ) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final frame = await png(tester, 640, 360);
      final harness = Harness(snapshot(layout: beside('text', _doc)));
      harness.backend.files[_doc] = text(
        _doc,
        '# Kit\n\n![The demo](demo.mp4)\n',
        mime: 'text/markdown',
      );
      harness.backend.files[clip] = video;
      harness.backend.stills[clip] = FileContent(
        path: clip,
        mime: 'image/jpeg',
        size: Int64(frame.length),
        data: frame,
        sha256: 'm1',
        preview: FilePreview.FILE_PREVIEW_MADE,
        originalPixelWidth: 1920,
        originalPixelHeight: 1080,
      );
      tester.view.padding = const FakeViewPadding(top: 59, bottom: 34);
      await harness.show(tester, size: const Size(393, 852));
      await pumpFrames(tester);
      await tester.tap(find.bySemanticsLabel(RegExp('^More options for ')));
      await pumpFrames(tester);
      await tester.tap(find.text('notes.md').last);
      await pumpFrames(tester);
      await _working(tester);
      final still = find.byType(Image);
      expect(still, findsOneWidget);
      expect(tester.getSize(still).width, lessThanOrEqualTo(393));
      expect(tester.getSize(still).width, greaterThan(300));

      await tester.tap(still);
      await playing(tester);
      expect(FakePlayback.made.single.state.value.playing, isTrue);
      expect(find.byType(Timeline), findsOneWidget);
      expect(harness.backend.sent.where((m) => m.hasSetLayout()), isEmpty);

      await tester.tap(find.bySemanticsLabel('Open'));
      await pumpFrames(tester);
      await _working(tester);
      // A page over the document, not a pane in its place.
      expect(find.byType(VideoViewer), findsOneWidget);
      expect(harness.backend.sent.where((m) => m.hasSetLayout()), isEmpty);
    });

    testWidgets('one the Claktory could not make a frame of still plays', (
      tester,
    ) async {
      final harness = Harness(snapshot(layout: beside('text', _doc)));
      harness.backend.files[_doc] = text(
        _doc,
        '![](demo.mp4)\n',
        mime: 'text/markdown',
      );
      harness.backend.files[clip] = video;
      harness.backend.stills[clip] = FileContent(
        path: clip,
        size: Int64(movie.length),
        sha256: 'm1',
        preview: FilePreview.FILE_PREVIEW_UNAVAILABLE,
      );
      await harness.show(tester, size: const Size(1400, 900));
      await _working(tester);
      expect(find.text('demo.mp4'), findsOneWidget);
      await tester.tap(find.text('demo.mp4'));
      await playing(tester);
      expect(FakePlayback.made.single.state.value.playing, isTrue);
    });
  });

  testWidgets('a missing video says so under its words', (tester) async {
    await _show(tester, '![The demo](demo.mov)\n');
    expect(find.text("Can't show demo.mov"), findsOneWidget);
  });

  testWidgets(
    'on an iPhone a picture fits the screen, a touch and hold '
    'offers Open and Share…, Open opens it over the document, and Back comes back to it',
    (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final bytes = await png(tester, 1200, 600);
      final harness = Harness(snapshot(layout: beside('text', _doc)));
      harness.backend.files[_doc] = text(
        _doc,
        '# Kit\n\n![The banner](banner.png)\n',
        mime: 'text/markdown',
      );
      harness.backend.files['/w/docs/banner.png'] = _png(
        '/w/docs/banner.png',
        bytes,
      );
      tester.view.padding = const FakeViewPadding(top: 59, bottom: 34);
      await harness.show(tester, size: const Size(393, 852));
      await pumpFrames(tester);
      await tester.tap(find.bySemanticsLabel(RegExp('^More options for ')));
      await pumpFrames(tester);
      await tester.tap(find.text('notes.md').last);
      await pumpFrames(tester);
      await _working(tester);
      final picture = find.byType(RawImage);
      expect(picture, findsOneWidget);
      expect(tester.getSize(picture).width, lessThanOrEqualTo(393));
      expect(tester.getSize(picture).width, greaterThan(300));

      await tester.longPress(picture);
      await pumpFrames(tester);
      expect(find.text('Open'), findsOneWidget);
      expect(find.text('Download'), findsNothing);
      expect(find.text('Share…'), findsOneWidget);
      await tester.tap(find.text('Open'));
      await pumpFrames(tester);
      await _working(tester);
      // A page over the document, not a pane in its place.
      expect(find.byType(ImageViewer), findsOneWidget);
      expect(harness.backend.sent.where((m) => m.hasSetLayout()), isEmpty);
      // Back comes back to the document.
      await tester.tap(find.bySemanticsLabel('Back').last);
      await pumpFrames(tester);
      expect(find.byType(ImageViewer), findsNothing);
      expect(find.text('Kit'), findsOneWidget);
      expect(find.byType(RawImage), findsOneWidget);
    },
  );

  testWidgets('in a conversation, with no file to start from, a picture is '
      'its words as before, and nothing is read', (tester) async {
    final harness = Harness(snapshot());
    await harness.show(
      tester,
      home: const Markdown('Look: ![A shot](shot.png) here.'),
    );
    await tester.pump();
    expect(find.textContaining('A shot'), findsOneWidget);
    expect(_readPaths(harness), isEmpty);
  });
}
