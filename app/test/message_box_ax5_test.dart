// The message box across a window just wide enough for its desktop row
// (600) at the largest text size (AX5), where an agent that can't run
// leaves the field's place to why and its buttons: everything fits the
// box, the buttons going under the words, on an iPad, a Windows window and
// an Android tablet alike.
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/message_box.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'ipad/as_ipad.dart';
import 'panes_test.dart' show snapshot;

const _ax5 = 53 / 17;

void main() {
  for (final (device, size) in [
    ('an iPad', const Size(600, 900)),
    ('a Windows window', const Size(600, 900)),
    ('an Android tablet', const Size(960, 600)),
  ]) {
    for (final (state, buttons) in [
      ('with no model available', ['Change model…', 'Sign in…']),
      ('with no model connected', ['Connect a model…']),
    ]) {
      testWidgets('on $device at 600 and AX5, an agent $state: why and every '
          'button inside the box', (tester) async {
        switch (device) {
          case 'an iPad':
            asIPad();
          case 'a Windows window':
            debugDefaultTargetPlatformOverride = TargetPlatform.windows;
            addTearDown(() => debugDefaultTargetPlatformOverride = null);
        }
        tester.platformDispatcher.textScaleFactorTestValue = _ax5;
        addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
        final workspace = snapshot();
        workspace.agents[1].modelAvailable = false;
        if (buttons.length > 1) workspace.models.add(Model(id: 'm'));
        final harness = Harness(workspace);
        await harness.show(
          tester,
          size: size,
          home: Align(
            alignment: Alignment.bottomCenter,
            child: MessageBox(
              target: AgentMessageTarget(
                harness.backend.workspace.workspace.agents[1],
                harness.backend,
              ),
              onSent: () {},
            ),
          ),
        );
        await pumpFrames(tester);
        expect(tester.takeException(), isNull);
        final box = tester.getRect(find.byType(MessageBox));
        expect(
          find.descendant(
            of: find.byType(MessageBox),
            matching: find.textContaining('Builder'),
          ),
          findsOneWidget,
        );
        for (final label in buttons) {
          final button = find.ancestor(
            of: find.descendant(
              of: find.byType(MessageBox),
              matching: find.text(label),
            ),
            matching: find.byType(Button),
          );
          final rect = tester.getRect(button);
          expect(
            box.left <= rect.left && rect.right <= box.right,
            isTrue,
            reason: '$label at $rect, the box at $box',
          );
        }
      });
    }
  }
}
