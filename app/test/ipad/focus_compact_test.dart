// Focus mode on a narrow iPad (Slide Over, a ⅓ Split View): the phone's
// one-card screen, with ⋯ ˄ ˅ at its header's end, each a finger's
// target, the title giving way at the largest text rather than them; ⋯
// has Resolve. With SHOTS set, PNGs of the header at 320pt:
//   SHOTS=/tmp/compact flutter test test/ipad/focus_compact_test.dart
// test-bundle: alone (loads the app's fonts)
import 'dart:io';
import 'dart:ui' as ui;

import 'package:factory_app/ipad/workbench.dart'
    show WorkbenchFocus, WorkbenchScope;
import 'package:factory_app/mobile/header.dart' show HeaderButton, PhoneHeader;
import 'package:factory_app/mobile/needs_you_phone.dart' show PhoneNeedsYou;
import 'package:factory_app/needs_you_focus.dart' show setFocusMode;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/shell.dart' show Shell;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import '../phone_sizes_test.dart' show loadGeist;
import 'as_ipad.dart';

Future<void> _shot(WidgetTester tester, String name) async {
  final folder = Platform.environment['SHOTS'];
  if (folder == null) return;
  final boundary = tester.binding.renderViews.first;
  final layer = boundary.debugLayer! as OffsetLayer;
  final image = await tester.runAsync(
    () => layer.toImage(Offset.zero & boundary.size, pixelRatio: 2),
  );
  final bytes = await tester.runAsync(
    () => image!.toByteData(format: ui.ImageByteFormat.png),
  );
  Directory(folder).createSync(recursive: true);
  File('$folder/$name.png').writeAsBytesSync(bytes!.buffer.asUint8List());
}

Entry _ask(int seq, {bool talk = false}) => Entry(
  seq: Int64(seq),
  timestampMs: Int64(DateTime(2026, 11, 26, 9).millisecondsSinceEpoch),
  askPerson: AskPerson(
    id: 'q$seq',
    title: 'Question $seq',
    thread: [if (talk) AskThreadMessage(fromAgent: true, text: 'Or Sunday?')],
  ),
);

Future<Harness> _show(WidgetTester tester, double scale) async {
  asIPad();
  tester.platformDispatcher.textScaleFactorTestValue = scale;
  addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
  final harness = Harness(
    Workspace(
      agents: [
        Agent(
          id: 'mista',
          name: 'Mistakenly Long-Named Backend Agent',
          waitingSeqs: [Int64(7), Int64(8)],
        ),
      ],
    ),
  );
  harness.backend.entriesById
    ..['mista/7'] = _ask(7, talk: true)
    ..['mista/8'] = _ask(8);
  final focus = WorkbenchFocus();
  addTearDown(focus.dispose);
  await harness.show(
    tester,
    size: const Size(320, 1032),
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

Finder _button(String label) => find.descendant(
  of: find.byType(PhoneHeader),
  matching: find.byWidgetPredicate(
    (widget) => widget is HeaderButton && widget.label == label,
  ),
);

void main() {
  setUpAll(loadGeist);

  for (final (name, scale) in [('1x', 1.0), ('ax5', 53 / 17)]) {
    testWidgets('320pt at $name: ⋯ ˄ ˅ whole at the header\'s end, ⋯ has '
        'Resolve', (tester) async {
      final harness = await _show(tester, scale);
      expect(find.byType(PhoneNeedsYou), findsOneWidget);
      final buttons = [
        _button('More for this request'),
        _button('Previous'),
        _button('Next'),
      ];
      for (final button in buttons) {
        expect(button, findsOneWidget);
        final size = tester.getSize(button);
        expect(size.width, greaterThanOrEqualTo(44));
        expect(size.height, greaterThanOrEqualTo(44));
      }
      final right = tester.getTopRight(find.byType(PhoneHeader)).dx;
      expect(tester.getTopRight(buttons.last).dx, lessThanOrEqualTo(right));
      expect(
        tester.getTopLeft(buttons[0]).dx,
        lessThan(tester.getTopLeft(buttons[1]).dx),
      );
      expect(tester.takeException(), isNull);
      await _shot(tester, 'compact-320-$name');

      await tester.tap(buttons.first);
      await pumpFrames(tester);
      await tester.tap(find.text('Resolve').last);
      await pumpFrames(tester);
      await settle(tester);
      expect(
        harness.backend.sent.where(
          (sent) => sent.hasAnswerAsk() && sent.answerAsk.resolve,
        ),
        hasLength(1),
      );
    });
  }
}
