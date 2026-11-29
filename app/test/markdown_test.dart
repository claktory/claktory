import 'package:factory_app/identity.dart';
import 'package:factory_app/loopback_forward.dart' show linkLauncher;
import 'package:factory_app/markdown.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

const _sample = '''# Title

A paragraph with **bold** and `code`.

- one
- two

> Quoted text.

```
let x = 1;
```

| A | B |
|---|---|
| c | d |
''';

Future<void> _show(WidgetTester tester, Widget child) => tester.pumpWidget(
  Directionality(
    textDirection: TextDirection.ltr,
    child: MediaQuery(
      data: const MediaQueryData(),
      child: SingleChildScrollView(child: child),
    ),
  ),
);

void main() {
  testWidgets('without a text block builder, every block is a plain Text', (
    tester,
  ) async {
    await _show(tester, const Markdown(_sample));
    // The transcript's path: the blocks are Text widgets, each straight
    // under the layout around it, with nothing wrapped around them.
    final texts = tester.widgetList<Text>(find.byType(Text)).toList();
    expect(
      [for (final text in texts) text.data ?? text.textSpan!.toPlainText()],
      [
        'Title',
        'A paragraph with bold and code.',
        '•',
        'one',
        '•',
        'two',
        'Quoted text.',
        'let x = 1;',
        'A',
        'B',
        'c',
        'd',
      ],
    );
    for (final text in find.byType(Text).evaluate()) {
      final parent = text.findAncestorWidgetOfExactType<KeyedSubtree>();
      expect(parent, isNull);
    }
  });

  testWidgets(
    "a Markdown file's HTML shows nothing; an agent's words show it",
    (tester) async {
      const text = '''<!-- reviewed -->
Some <kbd>Esc</kbd> words<!-- note -->.

<div align="center">
  <img src="a.png">
</div>

<!-- heading -->
Heading
-------
''';
      List<String> shown() => [
        for (final t in tester.widgetList<Text>(find.byType(Text)))
          t.data ?? t.textSpan!.toPlainText(),
      ];
      await _show(tester, const Markdown(text, files: _NoFiles()));
      expect(shown(), ['Some Esc words.', 'Heading']);
      await _show(tester, const Markdown(text));
      expect(shown().first, '<!-- reviewed -->');
    },
  );

  testWidgets('a text block builder gets every block in reading order', (
    tester,
  ) async {
    final seen = <(int, String)>[];
    await _show(
      tester,
      Markdown(
        _sample,
        textBlock: (index, span, build) {
          seen.add((index, span.toPlainText()));
          return KeyedSubtree(key: ValueKey(index), child: build(span));
        },
      ),
    );
    expect(seen, [
      (0, 'Title'),
      (1, 'A paragraph with bold and code.'),
      (2, 'one'),
      (3, 'two'),
      (4, 'Quoted text.'),
      (5, 'let x = 1;'),
      (6, 'A'),
      (7, 'B'),
      (8, 'c'),
      (9, 'd'),
    ]);
    // What it builds is what shows, styled as before.
    expect(find.text('A paragraph with bold and code.'), findsOneWidget);
    expect(find.byKey(const ValueKey(5)), findsOneWidget);
  });

  group('tables', () {
    const table = '''| | What | Cost | Why |
|---|---|---|---|
| 1 | **External SSD, 1–2 TB, USB-C** (Samsung T7 Shield, Crucial X9/X10 Pro, SanDisk Extreme) | ~\$90–100 (1 TB), ~\$130–180 (2 TB) | Time Machine wants a disk of its own, and an SSD restores a whole Mac fast |
| 2 | **Backblaze Personal Backup** | **\$99/year** per computer, unlimited data | The off-site copy, for theft, fire or a drink on the desk |
''';

    // The same widget each time, as a pane being resized keeps it: only
    // its place changes.
    final markdowns = <String, Markdown>{};
    Future<void> showIn(
      WidgetTester tester,
      double width,
      String text, {
      EdgeInsets screenEdges = EdgeInsets.zero,
    }) => tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: MediaQuery(
          data: MediaQueryData(padding: screenEdges),
          child: SingleChildScrollView(
            child: Align(
              alignment: Alignment.topLeft,
              child: SizedBox(
                width: width,
                child: markdowns.putIfAbsent(text, () => Markdown(text)),
              ),
            ),
          ),
        ),
      ),
    );

    ScrollPosition sideways(WidgetTester tester) => tester
        .state<ScrollableState>(
          find.byWidgetPredicate(
            (widget) =>
                widget is Scrollable &&
                widget.axisDirection == AxisDirection.right,
          ),
        )
        .position;

    testWidgets('a wide table wraps its words to show every column in a '
        "narrow place, and doesn't scroll", (tester) async {
      await showIn(tester, 600, table);
      expect(sideways(tester).maxScrollExtent, 0);
      for (final words in ['Cost', 'Why', 'The off-site copy']) {
        final cell = tester.getRect(find.textContaining(words).first);
        expect(cell.right, lessThanOrEqualTo(600), reason: words);
      }
      expect(
        tester.getSize(find.textContaining('Backblaze Personal').first).height,
        greaterThan(30),
        reason: 'wrapped over lines',
      );
    });

    testWidgets('a table that fits keeps its words on one line, and follows '
        'its place when it grows', (tester) async {
      const short = '''| What | Cost | Why |
|---|---|---|
| An SSD | \$90 | Fast restores |
''';
      await showIn(tester, 600, short);
      final narrow = tester.getRect(find.text('Why'));
      await showIn(tester, 500, short);
      expect(tester.getRect(find.text('Why')), narrow);
      expect(sideways(tester).maxScrollExtent, 0);
      expect(tester.getSize(find.text('Fast restores')).height, lessThan(30));
      await showIn(tester, 600, table);
      final squeezed = tester.getRect(find.text('Why'));
      await showIn(tester, 790, table);
      final wide = tester.getRect(find.text('Why'));
      expect(wide.left, greaterThan(squeezed.left));
      await showIn(tester, 600, table);
      expect(tester.getRect(find.text('Why')), squeezed);
    });

    testWidgets('a table wider than its longest words scrolls sideways under '
        'a scroll bar', (tester) async {
      final many = [
        '| ${List.filled(8, 'Unbreakable heading').join(' | ')} |',
        '|${List.filled(8, '---').join('|')}|',
        '| ${List.filled(8, 'a b c d e f g h i j k l m n o p').join(' | ')} |',
      ].join('\n');
      // An iPad's home indicator at the screen's foot.
      await showIn(
        tester,
        380,
        many,
        screenEdges: const EdgeInsets.only(bottom: 20),
      );
      final position = sideways(tester);
      expect(position.maxScrollExtent, greaterThan(0));
      // Each column as narrow as its longest word.
      expect(
        tester.getSize(find.text('Unbreakable heading').first).height,
        greaterThan(30),
      );
      expect(
        tester
            .getSize(find.text('a b c d e f g h i j k l m n o p').first)
            .height,
        greaterThan(60),
      );
      final bar = tester.widget<RawScrollbar>(find.byType(RawScrollbar));
      expect(bar.thumbVisibility, isTrue);
      await tester.pump();
      final below = tester.getRect(find.byType(Table)).bottom;
      expect(
        tester.getRect(find.byType(RawScrollbar)).bottom,
        greaterThan(below + 6),
        reason: 'room under the table for the bar',
      );
      // The thumb paints in that room, under the last row's words.
      await tester.pumpAndSettle();
      final top = tester.getRect(find.byType(RawScrollbar)).top;
      expect(
        find.byType(RawScrollbar),
        paints..something((method, arguments) {
          if (method != #drawRRect) return false;
          final thumb = arguments.first as RRect;
          return thumb.top >= below - top;
        }),
      );
    });
  });

  group('links', () {
    late List<Uri> opened;
    setUp(() {
      opened = [];
      linkLauncher = (url) async {
        opened.add(url);
        return true;
      };
    });
    tearDown(() => linkLauncher = null);

    Future<void> showIn(
      WidgetTester tester,
      Widget child, {
      Brightness brightness = Brightness.light,
    }) => tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: MediaQuery(
          // A computer's window: by touch, links have no underline.
          data: MediaQueryData(
            platformBrightness: brightness,
            size: const Size(1200, 900),
          ),
          child: Overlay(initialEntries: [OverlayEntry(builder: (_) => child)]),
        ),
      ),
    );

    /// The style [text] is drawn in, with what it inherits.
    TextStyle styleOf(WidgetTester tester, String text) {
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

    Offset centerOf(WidgetTester tester, String text) {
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

    for (final brightness in Brightness.values) {
      testWidgets('a link is in the link color, underlined faintly '
          '(${brightness.name})', (tester) async {
        await showIn(
          tester,
          const Markdown(
            'See [the docs](https://a.test/docs) and '
            'https://b.test/raw for more.',
          ),
          brightness: brightness,
        );
        final link = brightness == Brightness.dark
            ? const Color(0xFF6AA8FF)
            : const Color(0xFF1F5FD1);
        for (final text in ['the docs', 'https://b.test/raw']) {
          final style = styleOf(tester, text);
          expect(style.color, link, reason: text);
          expect(style.decoration, TextDecoration.underline);
          expect(style.decorationColor, link.withValues(alpha: 0.4));
        }
        // The text around them keeps its own color.
        expect(styleOf(tester, 'See ').color, isNot(link));
      });
    }

    testWidgets('hovered, its underline is full; pressed, it dims, and '
        'still opens', (tester) async {
      await showIn(
        tester,
        const Markdown('See [the docs](https://a.test/docs) now.'),
      );
      const link = Color(0xFF1F5FD1);
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: Offset.zero);
      addTearDown(mouse.removePointer);
      await mouse.moveTo(centerOf(tester, 'the docs'));
      await tester.pump();
      expect(styleOf(tester, 'the docs').decorationColor, link);
      // Hovering stays put: the rebuilt text doesn't leave and re-enter.
      await tester.pump();
      await tester.pump();
      expect(styleOf(tester, 'the docs').decorationColor, link);

      await mouse.down(centerOf(tester, 'the docs'));
      await tester.pump();
      expect(styleOf(tester, 'the docs').color, link.withValues(alpha: 0.7));
      await mouse.up();
      await tester.pump();
      expect(opened, [Uri.parse('https://a.test/docs')]);
      expect(styleOf(tester, 'the docs').color, link);

      await mouse.moveTo(centerOf(tester, 'now'));
      await tester.pump();
      expect(
        styleOf(tester, 'the docs').decorationColor,
        link.withValues(alpha: 0.4),
      );
    });

    testWidgets("on a bubble's fill, a link keeps the text's color", (
      tester,
    ) async {
      const white = Color(0xFFFFFFFF);
      await showIn(
        tester,
        const Markdown('See [the docs](https://a.test/docs).', color: white),
      );
      final style = styleOf(tester, 'the docs');
      expect(style.color, white);
      expect(style.decorationColor, white.withValues(alpha: 0.4));
    });

    testWidgets("muted text's links are in the link color too", (tester) async {
      await showIn(
        tester,
        Builder(
          builder: (context) => Markdown(
            'See [the docs](https://a.test/docs).',
            color: Palette.of(context).textMuted,
          ),
        ),
      );
      expect(styleOf(tester, 'the docs').color, const Color(0xFF1F5FD1));
    });

    testWidgets("a command's output shows its addresses in the link color", (
      tester,
    ) async {
      await showIn(
        tester,
        const CodeBlock('Open https://dash.test/x now.', links: true),
        brightness: Brightness.dark,
      );
      final style = styleOf(tester, 'https://dash.test/x');
      expect(style.color, const Color(0xFF6AA8FF));
      expect(style.decoration, TextDecoration.underline);
      await tester.tapOnText(find.textRange.ofSubstring('https://dash.test/x'));
      expect(opened, [Uri.parse('https://dash.test/x')]);
    });

    test('a long bare address shows as its host', () {
      const long = 'https://dash.cloudflare.com/profile/api-tokens';
      expect(shortAddress(long, long), 'dash.cloudflare.com/…');
      expect(
        shortAddress(
          'www.example.com/a/long/path/to/a/page',
          'http://www.example.com/a/long/path/to/a/page',
        ),
        'example.com/…',
      );
      // Short enough to show whole, or a link with words of its own.
      expect(shortAddress('https://a.test/x', 'https://a.test/x'), isNull);
      expect(shortAddress('the token page', long), isNull);
    });

    const long = 'https://dash.cloudflare.com/profile/api-tokens';

    testWidgets('with short links, a long bare address shows as its host, '
        'opens whole, and shows whole in a tip', (tester) async {
      await showIn(
        tester,
        const Markdown(
          'Make one at $long, as [the guide](https://a.test/guide) says.',
          shortLinks: true,
        ),
      );
      await tester.pump();
      expect(find.textContaining(long), findsNothing);
      final short = styleOf(tester, 'dash.cloudflare.com/…');
      expect(short.color, const Color(0xFF1F5FD1));
      expect(short.decoration, TextDecoration.underline);
      // A markdown link shows its words, as ever.
      expect(styleOf(tester, 'the guide').color, const Color(0xFF1F5FD1));

      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: Offset.zero);
      addTearDown(mouse.removePointer);
      await mouse.moveTo(centerOf(tester, 'dash.cloudflare.com/…'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 500));
      expect(find.text(long), findsOneWidget);
      // Below the pointer.
      expect(
        tester.getTopLeft(find.text(long)).dy,
        greaterThan(centerOf(tester, 'dash.cloudflare.com/…').dy),
      );

      // Not on the other link, nor off them.
      await mouse.moveTo(centerOf(tester, 'the guide'));
      await tester.pump();
      expect(find.text(long), findsNothing);
      await mouse.moveTo(Offset.zero);
      await tester.pump();
      expect(find.text(long), findsNothing);

      await tester.tapOnText(
        find.textRange.ofSubstring('dash.cloudflare.com/…'),
      );
      expect(opened, [Uri.parse(long)]);
    });

    testWidgets('without short links, an address shows whole', (tester) async {
      await showIn(tester, const Markdown('Make one at $long.'));
      expect(styleOf(tester, long).color, const Color(0xFF1F5FD1));
      expect(find.textContaining('…'), findsNothing);
    });

    testWidgets('a link that goes while hovered is let go quietly', (
      tester,
    ) async {
      await showIn(
        tester,
        const Markdown('See [the docs](https://a.test/docs).'),
      );
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: centerOf(tester, 'the docs'));
      addTearDown(mouse.removePointer);
      await tester.pump();
      await showIn(tester, const SizedBox());
      await mouse.moveTo(Offset.zero);
      await tester.pump();
      expect(tester.takeException(), isNull);
    });
  });
}

class _NoFiles implements MarkdownFiles {
  const _NoFiles();

  @override
  Widget? embed(String src, String alt) => null;

  @override
  VoidCallback? opener(BuildContext context, String src) => null;
}
