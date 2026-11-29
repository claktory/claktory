// Links in an agent's words: a link alone in its paragraph is the action
// the agent offers, a filled button saying where it goes; a path to a
// file is a link with the file glyph; and on a touch screen a long press
// on any link opens a menu titled with its whole address (Open, Copy
// Link), as a link has no hover there.
import 'package:factory_app/agent_paths.dart';
import 'package:factory_app/controls.dart' show Button, ExtensionGlyph;
import 'package:factory_app/loopback_forward.dart' show linkLauncher;
import 'package:factory_app/markdown.dart';
import 'package:factory_app/mobile/needs_you_phone.dart' show phoneThumbRow;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _mac = Size(1200, 900);
const _iphone = Size(393, 852);

/// Kai's files: the paths it wrote that are files, as the backend says.
AgentFiles _files() => AgentFiles(
  (agent, paths) async => {
    for (final path in paths)
      if (path == '~/notes/plan.md' || path == '/Users/kai/notes/plan.md')
        path: '/Users/kai/notes/plan.md',
  },
);

Future<Harness> _show(
  WidgetTester tester,
  String text, {
  Size size = _mac,
  AgentFiles? files,
}) async {
  final harness = Harness(Workspace());
  final markdown = Padding(
    padding: const EdgeInsets.all(16),
    child: Markdown(text),
  );
  await harness.show(
    tester,
    size: size,
    home: Align(
      alignment: Alignment.topLeft,
      child: SizedBox(
        width: size.width,
        child: files == null
            ? markdown
            : FilesOf(agentId: 'kai', files: files, child: markdown),
      ),
    ),
  );
  // The files' answers come after the build that asks.
  await tester.pump();
  await tester.pump();
  return harness;
}

/// Where [text] is drawn, in the middle of its words.
Offset _centerOf(WidgetTester tester, String text) {
  final found = find.textRange.ofSubstring(text).evaluate().first;
  final paragraph = found.renderObject;
  final box = paragraph
      .getBoxesForSelection(
        TextSelection(
          baseOffset: found.textRange.start,
          extentOffset: found.textRange.end,
        ),
      )
      .first
      .toRect();
  return paragraph.localToGlobal(box.center);
}

/// The style [text] is drawn in, with what it inherits.
TextStyle _styleOf(WidgetTester tester, String text) {
  for (final paragraph in tester.renderObjectList<RenderParagraph>(
    find.byType(RichText),
  )) {
    TextStyle? found;
    void visit(InlineSpan span, TextStyle inherited) {
      final style = inherited.merge(span.style);
      if (span is TextSpan) {
        if (span.text == text) found ??= style;
        for (final child in span.children ?? const <InlineSpan>[]) {
          visit(child, style);
        }
      }
    }

    visit(paragraph.text, const TextStyle());
    if (found != null) return found!;
  }
  throw StateError('no span "$text"');
}

void main() {
  late List<Uri> opened;
  setUp(() {
    opened = [];
    linkLauncher = (url) async {
      opened.add(url);
      return true;
    };
  });
  tearDown(() => linkLauncher = null);

  group('a link alone in its paragraph', () {
    testWidgets("is a filled button with the agent's words, ↗, and the "
        'whole address under the pointer', (tester) async {
      await _show(
        tester,
        'The console has the setting.\n\n'
        '[Open the Hetzner console](https://console.hetzner.cloud/projects)',
      );
      final button = find.widgetWithText(Button, 'Open the Hetzner console');
      expect(button, findsOneWidget);
      expect(tester.widget<Button>(button).filled, isTrue);
      expect(tester.widget<Button>(button).primary, isFalse);
      expect(
        find.descendant(
          of: button,
          matching: find.byWidgetPredicate(
            (w) => w is ExtensionGlyph && w.icon == 'arrow-up-right',
          ),
        ),
        findsOneWidget,
      );
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: tester.getCenter(button));
      addTearDown(mouse.removePointer);
      await tester.pump(const Duration(milliseconds: 400));
      expect(
        find.text('https://console.hetzner.cloud/projects'),
        findsOneWidget,
      );
      await tester.tap(button);
      await tester.pump();
      expect(opened, [Uri.parse('https://console.hetzner.cloud/projects')]);
    });

    testWidgets('its address as its words reads "Open" and the host', (
      tester,
    ) async {
      await _show(tester, 'https://www.appstoreconnect.apple.com/apps/123');
      expect(
        find.widgetWithText(Button, 'Open appstoreconnect.apple.com'),
        findsOneWidget,
      );
    });

    testWidgets('long words, or a link in a sentence, stay a link', (
      tester,
    ) async {
      await _show(
        tester,
        '[Read the whole migration guide before you start](https://a.test/g)'
        '\n\nOr see [the docs](https://a.test/docs) first.',
      );
      expect(find.byType(Button), findsNothing);
    });

    testWidgets("on an iPhone it's full width and as tall as the thumb row; "
        'held, its menu names the address', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      await _show(
        tester,
        '[Open Stripe](https://dashboard.stripe.com/keys)',
        size: _iphone,
      );
      final button = find.widgetWithText(Button, 'Open Stripe');
      expect(tester.getSize(button).height, phoneThumbRow);
      expect(tester.getSize(button).width, _iphone.width - 32);
      await tester.longPress(button);
      await tester.pumpAndSettle();
      expect(find.text('https://dashboard.stripe.com/keys'), findsOneWidget);
      expect(find.text('Copy Link'), findsOneWidget);
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();
      expect(opened, [Uri.parse('https://dashboard.stripe.com/keys')]);
    });

    testWidgets('a path to a file alone is a button with the file glyph', (
      tester,
    ) async {
      await _show(tester, '~/notes/plan.md', files: _files());
      final button = find.widgetWithText(Button, 'Open plan.md');
      expect(button, findsOneWidget);
      expect(
        find.descendant(
          of: button,
          matching: find.byWidgetPredicate(
            (w) => w is ExtensionGlyph && w.icon == 'file',
          ),
        ),
        findsOneWidget,
      );
    });
  });

  testWidgets('a path to a file in a sentence is a link with the file '
      "glyph; one that's no file stays words", (tester) async {
    await _show(
      tester,
      'I wrote it to /Users/kai/notes/plan.md, not /Users/kai/gone.md.',
      files: _files(),
    );
    expect(
      find.byWidgetPredicate((w) => w is ExtensionGlyph && w.icon == 'file'),
      findsOneWidget,
    );
    expect(
      _styleOf(tester, '/Users/kai/notes/plan.md').decoration,
      TextDecoration.underline,
    );
    expect(find.byType(Button), findsNothing);
  });

  group('on an iPhone, a link in a sentence', () {
    void onIos() {
      debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
    }

    testWidgets('has no underline, and a tap opens it', (tester) async {
      onIos();
      await _show(
        tester,
        'See [the docs](https://a.test/docs) first.',
        size: _iphone,
      );
      expect(_styleOf(tester, 'the docs').decoration, TextDecoration.none);
      await tester.tapAt(_centerOf(tester, 'the docs'));
      await tester.pump();
      expect(opened, [Uri.parse('https://a.test/docs')]);
    });

    testWidgets('held, offers Open and Copy Link under its whole address', (
      tester,
    ) async {
      onIos();
      final copied = <String>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        (call) async {
          if (call.method == 'Clipboard.setData') {
            copied.add((call.arguments as Map)['text'] as String);
          }
          return null;
        },
      );
      addTearDown(
        () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          SystemChannels.platform,
          null,
        ),
      );
      await _show(
        tester,
        'See [the docs](https://a.test/docs) first.',
        size: _iphone,
      );
      await tester.longPressAt(_centerOf(tester, 'the docs'));
      await tester.pumpAndSettle();
      expect(opened, isEmpty, reason: 'held, not tapped');
      expect(find.text('https://a.test/docs'), findsOneWidget);
      await tester.tap(find.text('Copy Link'));
      await tester.pumpAndSettle();
      expect(copied, ['https://a.test/docs']);
      expect(opened, isEmpty);
    });
  });

  testWidgets("in an iPhone's Needs you, a link in a request's words is "
      "held for its menu, inside the request's selectable text", (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(
      Workspace(
        projects: [Project(id: 'p1', name: 'Factory')],
        agents: [
          Agent(
            id: 'kai',
            name: 'Kai',
            projectId: 'p1',
            modelAvailable: true,
            waitingSeqs: [Int64(9)],
          ),
        ],
      ),
    );
    harness.backend.entriesById['kai/9'] = Entry(
      seq: Int64(9),
      timestampMs: Int64(1000),
      askPerson: AskPerson(
        id: 'ask9',
        title: 'Check the release notes',
        body: 'They are on [the release page](https://a.test/notes) now.',
        state: AskPersonState.ASK_PERSON_STATE_PENDING,
      ),
    );
    await harness.show(tester, size: _iphone);
    await settle(tester);
    harness.page.value = AppPage.inbox;
    await pumpFrames(tester);
    await settle(tester);
    await tester.tap(find.text('Check the release notes').first);
    await pumpFrames(tester);
    await settle(tester);
    await tester.longPressAt(_centerOf(tester, 'the release page'));
    await tester.pumpAndSettle();
    expect(find.text('https://a.test/notes'), findsOneWidget);
    expect(find.text('Copy Link'), findsOneWidget);
    await tester.tap(find.text('Open'));
    await tester.pumpAndSettle();
    expect(opened, [Uri.parse('https://a.test/notes')]);
  });
}
