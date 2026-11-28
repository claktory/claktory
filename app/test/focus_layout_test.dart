// Focus mode's layout on each device: Settings → Display → Focus mode's
// three switches show this device's, the defaults until it changes one,
// and each sends only the part it changes.
import 'package:factory_app/controls.dart' show Toggle;
import 'package:factory_app/focus_layout.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show workspace;
import 'harness.dart';

bool _on(WidgetTester tester, String label) => tester
    .widget<Toggle>(
      find.byWidgetPredicate(
        (widget) => widget is Toggle && widget.label == label,
      ),
    )
    .value;

Future<Harness> _display(
  WidgetTester tester, {
  List<FocusLayout> layouts = const [],
  Size size = const Size(1200, 900),
}) async {
  final snapshot = workspace()..settings.focusLayouts.addAll(layouts);
  final harness = Harness(snapshot);
  await harness.show(tester, size: size);
  await pumpFrames(tester);
  harness.page.value = AppPage.settings;
  await settle(tester);
  return harness;
}

void main() {
  test("a device that never changed it has the list and requests' "
      "conversation, but not reviews'; another device's doesn't count", () {
    final others = Workspace(
      settings: Settings(
        focusLayouts: [FocusLayout(device: 'ipad-1', showList: false)],
      ),
    );
    final here = focusLayoutOf(others, 'local');
    expect(here.showList, isTrue);
    expect(here.showConversation, isTrue);
    expect(here.showReviewConversation, isFalse);
    expect(focusLayoutOf(others, 'ipad-1').showList, isFalse);
  });

  testWidgets("Display's switches show this device's layout, and each "
      'sends only what it changes', (tester) async {
    final harness = await _display(
      tester,
      layouts: [
        FocusLayout(
          device: 'local',
          showList: false,
          showConversation: true,
          showReviewConversation: true,
        ),
        FocusLayout(device: 'ipad-1', showList: true),
      ],
    );
    await revealInSettings(
      tester,
      find.text('Show the conversation beside other requests'),
      section: 'display',
    );
    expect(_on(tester, 'Show the list'), isFalse);
    expect(_on(tester, 'Show the conversation beside reviews'), isTrue);
    expect(_on(tester, 'Show the conversation beside other requests'), isTrue);

    await tester.tap(find.text('Show the list'));
    await pumpFrames(tester);
    var sent = harness.last.setFocusLayout;
    expect(sent.hasShowList(), isTrue);
    expect(sent.showList, isTrue);
    expect(sent.hasShowConversation(), isFalse);
    expect(sent.hasShowReviewConversation(), isFalse);

    await tester.tap(find.text('Show the conversation beside reviews'));
    await pumpFrames(tester);
    sent = harness.last.setFocusLayout;
    expect(sent.hasShowReviewConversation(), isTrue);
    expect(sent.showReviewConversation, isFalse);
    expect(sent.hasShowList(), isFalse);
    expect(sent.hasShowConversation(), isFalse);
  });

  testWidgets('a phone has no focus mode, so no switches for it', (
    tester,
  ) async {
    await _display(tester, size: const Size(390, 844));
    expect(find.text('Show the list', skipOffstage: false), findsNothing);
  });
}
