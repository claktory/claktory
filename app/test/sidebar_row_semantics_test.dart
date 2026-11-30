// The sidebar's rows to a screen reader: each is a button, as Narrator on
// Windows and VoiceOver say it, and the one that's open is selected.
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart' show SemanticsNode, Size;
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

void main() {
  for (final platform in [TargetPlatform.windows, TargetPlatform.macOS]) {
    testWidgets('on ${platform.name}, rows are buttons and the open '
        "agent's is selected", (tester) async {
      debugDefaultTargetPlatformOverride = platform;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final semantics = tester.ensureSemantics();
      final harness = Harness(
        Workspace(
          projects: [Project(id: 'p1', name: 'Factory')],
          agents: [
            Agent(
              id: 'kai',
              name: 'Kai',
              projectId: 'p1',
              modelAvailable: true,
            ),
            Agent(id: 'mo', name: 'Mo', projectId: 'p1', modelAvailable: true),
          ],
          chats: [Chat(id: 'c1', title: 'Old chat')],
          selectedAgentId: 'kai',
        ),
      );
      await harness.show(tester, size: const Size(1200, 800));
      await settle(tester);
      SemanticsNode row(String text) =>
          tester.getSemantics(find.text(text).first);
      for (final text in ['Needs you', 'Kai', 'Mo', 'Factory', 'Old chat']) {
        expect(row(text), isSemantics(isButton: true), reason: text);
      }
      expect(row('Kai'), isSemantics(isSelected: true));
      expect(row('Mo'), isSemantics(isSelected: false));
      expect(row('Needs you'), isSemantics(isSelected: false));
      semantics.dispose();
    });
  }
}
