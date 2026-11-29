// The desktop message box to a screen reader: one text field as big as the
// box it's drawn in, never the conversation above it, so a screen reader's
// focus rectangle (and a click at its middle) lands on the box.
import 'package:factory_app/message_box.dart' show MessageBox;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'phone_test.dart' show workspace;

void main() {
  testWidgets(
    "the message box is a text field no bigger than the box it's drawn in",
    (tester) async {
      final semantics = tester.ensureSemantics();
      final harness = Harness(workspace());
      await harness.show(tester, size: const Size(1400, 900));
      await pumpFrames(tester);
      final box = find.byType(MessageBox);
      final node = tester.getSemantics(
        find.descendant(of: box, matching: find.byType(EditableText)),
      );
      expect(node.label, startsWith('Message '));
      expect(node.flagsCollection.isTextField, isTrue);
      final drawn = tester.getRect(box);
      expect(node.rect.height, lessThanOrEqualTo(drawn.height));
      expect(node.rect.width, lessThanOrEqualTo(drawn.width));
      semantics.dispose();
    },
    variant: TargetPlatformVariant.only(TargetPlatform.windows),
  );
}
