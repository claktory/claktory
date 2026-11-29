import 'package:factory_app/agent_paths.dart';
import 'package:factory_app/controls.dart' show ExtensionGlyph;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show builder, workspace;
import 'harness.dart';

void main() {
  test('inline code that could be a path is asked about; code that '
      "couldn't isn't", () {
    for (final path in [
      'mac-backup-guide.md',
      'src/lib.rs',
      '~/notes/plan.md',
      '/Users/me/factory/README.md',
      'app/lib/',
      'Makefile.am',
    ]) {
      expect(pathLike(path), isTrue, reason: path);
    }
    for (final code in [
      'flutter test',
      'https://example.com/a.md',
      'foo.bar()',
      'a = b.c',
      'x',
      '--dry-run',
      'matt@example.com',
      '/',
      'ls | wc',
      '\$HOME/a.md',
      'v1.',
    ]) {
      expect(pathLike(code), isFalse, reason: code);
    }
  });

  test('absolute and home paths in plain text are found where they are, '
      "a sentence's last mark left off", () {
    const text =
        'Saved to /Users/me/work/guide.md. Also see ~/notes/plan.md, and '
        '(/tmp/a/b.txt); not and/or, not /usr, not 1/2.';
    final found = pathsIn(text).toList();
    expect(found.map((found) => found.path), [
      '/Users/me/work/guide.md',
      '~/notes/plan.md',
      '/tmp/a/b.txt',
    ]);
    for (final (:start, :path) in found) {
      expect(text.substring(start, start + path.length), path);
    }
  });

  test('paths are asked about together, once, and a path that was no file '
      'is asked about again only after a while', () async {
    final asked = <(String, List<String>)>[];
    final files = AgentFiles((agentId, paths) async {
      asked.add((agentId, paths));
      return {
        for (final path in paths)
          if (path == 'guide.md') path: '/w/guide.md',
      };
    });
    var heard = 0;
    files.addListener(() => heard++);
    expect(files.file('june', 'guide.md'), isNull);
    expect(files.file('june', 'missing.md'), isNull);
    expect(files.file('june', 'guide.md'), isNull);
    await pumpEventQueue();
    expect(asked, hasLength(1));
    expect(asked.single.$1, 'june');
    expect(asked.single.$2, ['guide.md', 'missing.md']);
    expect(heard, 1);
    expect(files.file('june', 'guide.md'), '/w/guide.md');
    expect(files.file('june', 'missing.md'), isNull);
    expect(files.file('mista', 'guide.md'), isNull, reason: 'by agent');
    await pumpEventQueue();
    expect(asked, hasLength(2));
    expect(asked.last.$2, ['guide.md']);
  });

  test('a lookup that fails links nothing, and is tried again later', () async {
    var tries = 0;
    final files = AgentFiles((_, _) async {
      tries++;
      throw StateError('gone');
    });
    expect(files.file('june', 'guide.md'), isNull);
    await pumpEventQueue();
    expect(files.file('june', 'guide.md'), isNull);
    await pumpEventQueue();
    expect(tries, 1);
  });

  testWidgets("in a conversation, the paths an agent's reply names are "
      'asked of its Claktory together, and only those it says are files '
      'link, with the file glyph', (tester) async {
    final harness = Harness(workspace(agents: [builder()]));
    harness.backend
      ..agentPaths['a1/guide.md'] = AgentPath(
        written: 'guide.md',
        path: '/w/guide.md',
        kind: AgentPathKind.AGENT_PATH_KIND_FILE,
      )
      ..agentPaths['a1/notes/'] = AgentPath(
        written: 'notes/',
        path: '/w/notes',
        kind: AgentPathKind.AGENT_PATH_KIND_FOLDER,
      );
    harness.backend.transcript.load(
      Transcript(
        agentId: 'a1',
        entries: [
          Entry(
            seq: Int64(1),
            assistant: AssistantText(
              text:
                  'Wrote `guide.md`; the drafts are in `notes/`, and '
                  '`gone.md` is no more.',
            ),
          ),
        ],
      ),
    );
    await harness.show(tester);
    await settle(tester);
    final asked = [
      for (final message in harness.backend.sent)
        if (message.hasResolveAgentPaths()) message.resolveAgentPaths,
    ];
    expect(asked, hasLength(1));
    expect(asked.single.agentId, 'a1');
    expect(asked.single.paths, containsAll(['guide.md', 'notes/', 'gone.md']));
    expect(
      find.byWidgetPredicate((w) => w is ExtensionGlyph && w.icon == 'file'),
      findsOneWidget,
    );
  });
}
