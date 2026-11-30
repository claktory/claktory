// A text field is named to a screen reader (VoiceOver, TalkBack, Narrator)
// on the text field itself: by its label when it has one, else by its
// placeholder, bordered or not, typed in or not.
import 'package:factory_app/controls.dart';
import 'package:flutter/rendering.dart' show SemanticsNode;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

Widget wrap(Widget child) =>
    WidgetsApp(color: const Color(0xFF000000), builder: (context, _) => child);

/// The label of the one text field on screen, as a screen reader gets it.
String _named(WidgetTester tester) {
  final fields = <SemanticsNode>[];
  void visit(SemanticsNode node) {
    if (node.getSemanticsData().flagsCollection.isTextField) fields.add(node);
    node.visitChildren((child) {
      visit(child);
      return true;
    });
  }

  visit(
    tester.binding.renderViews.first.owner!.semanticsOwner!.rootSemanticsNode!,
  );
  expect(fields, hasLength(1));
  return fields.single.getSemanticsData().label;
}

void main() {
  for (final platform in [
    TargetPlatform.macOS,
    TargetPlatform.iOS,
    TargetPlatform.android,
    TargetPlatform.windows,
  ]) {
    for (final bordered in [true, false]) {
      final where = '${platform.name}, ${bordered ? '' : 'un'}bordered';
      testWidgets('$where: named by its placeholder, typed in or not', (
        tester,
      ) async {
        final semantics = tester.ensureSemantics();
        final text = TextEditingController();
        addTearDown(text.dispose);
        await tester.pumpWidget(
          wrap(
            Center(
              child: SizedBox(
                width: 300,
                child: TextField(
                  controller: text,
                  placeholder: 'Or write your own answer',
                  bordered: bordered,
                ),
              ),
            ),
          ),
        );
        expect(_named(tester), 'Or write your own answer');
        text.text = 'Friday';
        await tester.pump();
        expect(_named(tester), 'Or write your own answer');
        semantics.dispose();
      }, variant: TargetPlatformVariant.only(platform));

      testWidgets('$where: named by its label over its placeholder', (
        tester,
      ) async {
        final semantics = tester.ensureSemantics();
        final text = TextEditingController();
        addTearDown(text.dispose);
        await tester.pumpWidget(
          wrap(
            Center(
              child: SizedBox(
                width: 300,
                child: TextField(
                  controller: text,
                  placeholder: 'Ask Lea anything',
                  semanticsLabel: 'Message Lea',
                  bordered: bordered,
                ),
              ),
            ),
          ),
        );
        expect(_named(tester), 'Message Lea');
        semantics.dispose();
      }, variant: TargetPlatformVariant.only(platform));
    }
  }
}
