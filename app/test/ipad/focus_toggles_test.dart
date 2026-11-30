// The list and the conversation in an iPad's focus mode, by the window's
// tier: beside the stage they follow this device's settings, and
// changing them changes the settings; over the stage the conversation
// never opens by itself and opens for the request shown only, the setting
// left alone; where the stage is alone, ⌃⌘S and the list's glyph open the
// list's popover.
import 'package:factory_app/controls.dart' show Button, GlyphButton;
import 'package:factory_app/ipad/commands.dart' show CommandMenu;
import 'package:factory_app/ipad/focus.dart';
import 'package:factory_app/ipad/workbench.dart'
    show WorkbenchFocus, WorkbenchScope;
import 'package:factory_app/needs_you_focus.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/shell.dart' show Shell;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import 'as_ipad.dart';

Entry _ask(int seq) => Entry(
  seq: Int64(seq),
  timestampMs: Int64(DateTime(2026, 11, 26, 9).millisecondsSinceEpoch),
  askPerson: AskPerson(id: 'q$seq', title: 'Question $seq'),
);

Future<Harness> _show(WidgetTester tester, Size size) async {
  asIPad();
  final harness = Harness(
    Workspace(
      agents: [
        Agent(id: 'june', name: 'June', waitingSeqs: [Int64(1), Int64(2)]),
      ],
    ),
  );
  harness.backend.entriesById
    ..['june/1'] = _ask(1)
    ..['june/2'] = _ask(2);
  final focus = WorkbenchFocus();
  addTearDown(focus.dispose);
  await harness.show(
    tester,
    size: size,
    home: WorkbenchScope(
      focus: focus,
      child: const Shell(rail: SizedBox(width: 56)),
    ),
  );
  await settle(tester);
  setFocusMode(harness.backend, true);
  await settle(tester);
  await settle(tester);
  return harness;
}

Future<void> _resize(WidgetTester tester, Size size) async {
  tester.view.physicalSize = size;
  tester.view.display.size = size;
  await settle(tester);
  await settle(tester);
}

final _conversation = find.byWidgetPredicate(
  (widget) =>
      widget is Button && widget.label == 'Conversation' ||
      widget is GlyphButton && widget.label == 'Conversation',
);

Finder _listGlyph() => find.byWidgetPredicate(
  (widget) =>
      widget is GlyphButton &&
      (widget.label == 'Show list' || widget.label == 'Hide list'),
);

List<SetFocusLayout> _layouts(Harness harness) => [
  for (final sent in harness.backend.sent)
    if (sent.hasSetFocusLayout()) sent.setFocusLayout,
];

void main() {
  testWidgets('full: the conversation follows the setting, and its toggle '
      'changes it; narrowed, it doesn\'t open by itself, opens for the '
      'request shown only, and widened, follows the setting again', (
    tester,
  ) async {
    final harness = await _show(tester, const Size(1376, 1032));
    expect(find.byType(FocusContext), findsOneWidget);

    await tester.tap(_conversation.first);
    await settle(tester);
    expect(find.byType(FocusContext), findsNothing);
    expect(_layouts(harness).single.showConversation, isFalse);

    await tester.tap(_conversation.first);
    await settle(tester);
    expect(find.byType(FocusContext), findsOneWidget);
    expect(_layouts(harness), hasLength(2));

    // Portrait: over the stage, shown in the settings, but not opened.
    await _resize(tester, const Size(1032, 1376));
    expect(find.byType(FocusContext), findsNothing);
    await tester.tap(_conversation.first);
    await settle(tester);
    expect(find.byType(FocusContext), findsOneWidget);
    expect(_layouts(harness), hasLength(2));
    // The next request comes without it.
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await settle(tester);
    expect(find.byType(FocusContext), findsNothing);

    await _resize(tester, const Size(1376, 1032));
    expect(find.byType(FocusContext), findsOneWidget);
    expect(_layouts(harness), hasLength(2));
  });

  testWidgets("full: Claktory's own alert has no conversation beside it, "
      'the setting left as it is; the next request has it back', (
    tester,
  ) async {
    final harness = await _show(tester, const Size(1376, 1032));
    expect(find.byType(FocusContext), findsOneWidget);
    await harness.apply(
      tester,
      harness.backend.workspace.workspace.deepCopy()
        ..alerts.add(
          Alert(
            id: 'a1',
            title: 'This computer is running out of space',
            urgent: true,
            sentMs: Int64(DateTime.now().millisecondsSinceEpoch),
          ),
        ),
    );
    await settle(tester);
    final stage = find.byType(FocusStage);
    if (find
        .descendant(
          of: stage,
          matching: find.text('This computer is running out of space'),
        )
        .evaluate()
        .isEmpty) {
      await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
      await settle(tester);
    }
    expect(
      find.descendant(
        of: stage,
        matching: find.text('This computer is running out of space'),
      ),
      findsWidgets,
    );
    expect(find.byType(FocusContext), findsNothing);
    expect(_layouts(harness), isEmpty);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
    await settle(tester);
    expect(find.byType(FocusContext), findsOneWidget);
  });

  testWidgets('full and paired: the list follows the setting, its glyph '
      'changes it, and Done goes in the header while it\'s hidden', (
    tester,
  ) async {
    final harness = await _show(tester, const Size(1376, 1032));
    expect(find.byType(FocusQueue), findsOneWidget);
    await tester.tap(_listGlyph());
    await settle(tester);
    expect(find.byType(FocusQueue), findsNothing);
    expect(_layouts(harness).single.showList, isFalse);
    expect(
      find.descendant(of: find.byType(FocusStage), matching: find.text('Done')),
      findsOneWidget,
    );

    await _resize(tester, const Size(1032, 1376));
    expect(find.byType(FocusQueue), findsNothing);
    await tester.tap(_listGlyph());
    await settle(tester);
    expect(find.byType(FocusQueue), findsOneWidget);
    expect(_layouts(harness).last.showList, isTrue);
  });

  testWidgets('the stage alone: ⌃⌘S and the list\'s glyph open the list\'s '
      'popover, the setting left alone', (tester) async {
    final harness = await _show(tester, const Size(744, 1133));
    expect(find.byType(FocusQueue), findsNothing);

    await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyS);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
    await settle(tester);
    expect(find.byType(FocusQueue), findsOneWidget);
    // A device whose menu also fired for that press: the same press, once.
    await TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .handlePlatformMessage(
          CommandMenu.channelName,
          const StandardMethodCodec().encodeMethodCall(
            MethodCall('run', {'id': 'focus.list'}),
          ),
          (_) {},
        );
    await settle(tester);
    expect(find.byType(FocusQueue), findsOneWidget);

    await tester.tap(_listGlyph());
    await settle(tester);
    expect(find.byType(FocusQueue), findsNothing);
    await tester.tap(_listGlyph());
    await settle(tester);
    expect(find.byType(FocusQueue), findsOneWidget);
    expect(_layouts(harness), isEmpty);
    expect(tester.widget<IPadFocus>(find.byType(IPadFocus)), isNotNull);
  });
}
