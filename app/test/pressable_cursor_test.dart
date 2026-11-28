// The pointing hand over anything clickable, its words too, even where
// the words around it can be selected.
import 'package:factory_app/controls.dart';
import 'package:factory_app/selection.dart' show SelectableArea;
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets("a clickable label in selectable text shows the hand; the "
      "text beside it the I-beam", (tester) async {
    await tester.pumpWidget(
      WidgetsApp(
        color: const Color(0xFF000000),
        builder: (context, _) => Overlay(
          initialEntries: [
            OverlayEntry(
              builder: (context) => Center(
                child: SelectableArea(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      const Text('Plain words'),
                      Pressable(
                        onTap: () {},
                        builder: (context, _) => const Text('Show'),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
    );
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    addTearDown(mouse.removePointer);
    await mouse.addPointer(location: tester.getCenter(find.text('Show')));
    await tester.pump();
    expect(
      RendererBinding.instance.mouseTracker.debugDeviceActiveCursor(1),
      SystemMouseCursors.click,
    );
    await mouse.moveTo(tester.getCenter(find.text('Plain words')));
    await tester.pump();
    expect(
      RendererBinding.instance.mouseTracker.debugDeviceActiveCursor(1),
      SystemMouseCursors.text,
    );
  });
}
