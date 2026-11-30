import 'package:factory_app/controls.dart';
import 'package:factory_app/mac_text_field_names.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

final _email = TextEditingController();

Widget _fields() => WidgetsApp(
  color: const Color(0xFF000000),
  builder: (context, _) => Stack(
    children: [
      Positioned(
        left: 40,
        top: 100,
        width: 300,
        height: 40,
        child: Semantics(
          textField: true,
          label: 'Search',
          child: const SizedBox.expand(),
        ),
      ),
      Positioned(
        left: 40,
        top: 200,
        width: 300,
        child: TextField(
          controller: _email,
          placeholder: 'Email of the first admin',
        ),
      ),
      Positioned(
        left: 40,
        top: 300,
        width: 300,
        height: 40,
        child: Semantics(textField: true, child: const SizedBox.expand()),
      ),
    ],
  ),
);

SemanticsNode _root() => RendererBinding
    .instance
    .renderViews
    .first
    .owner!
    .semanticsOwner!
    .rootSemanticsNode!;

void main() {
  testWidgets('each named text field, where the engine puts it, in the '
      "view's physical pixels; one with no name is left out", (tester) async {
    final semantics = tester.ensureSemantics();
    await tester.pumpWidget(_fields());
    final ratio = tester.view.devicePixelRatio;
    final fields = namedTextFields(_root());
    expect(fields.map((field) => field.name), [
      'Search',
      'Email of the first admin',
    ]);
    final search = fields.first.rect;
    final expected = Rect.fromLTWH(
      40 * ratio,
      100 * ratio,
      300 * ratio,
      40 * ratio,
    );
    expect(search.left, closeTo(expected.left, 0.01));
    expect(search.top, closeTo(expected.top, 0.01));
    expect(search.width, closeTo(expected.width, 0.01));
    expect(search.height, closeTo(expected.height, 0.01));
    expect(fields.map((field) => field.focused), [false, false]);
    await tester.tap(find.byType(TextField));
    await tester.pump();
    expect(namedTextFields(_root()).map((field) => field.focused), [
      false,
      true,
    ]);
    final email = fields.last.rect;
    final box = tester.getRect(find.byType(TextField));
    expect(email.center.dx / ratio, closeTo(box.center.dx, 1));
    expect(email.center.dy / ratio, closeTo(box.center.dy, 1));
    semantics.dispose();
  });

  testWidgets('on a Mac with a screen reader on, the names go to the Mac '
      'app after a frame, and again only when they change', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final sent = <List<Object?>>[];
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
      MacTextFieldNames.channel,
      (call) async {
        if (call.method == 'names') sent.add(call.arguments as List<Object?>);
        return null;
      },
    );
    addTearDown(
      () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        MacTextFieldNames.channel,
        null,
      ),
    );
    MacTextFieldNames.start();
    await tester.pumpWidget(_fields());
    await tester.pump();
    expect(sent, isEmpty, reason: 'no screen reader, nothing sent');

    final semantics = tester.ensureSemantics();
    await tester.pumpWidget(_fields());
    await tester.pump();
    expect(sent, hasLength(1));
    final ratio = tester.view.devicePixelRatio;
    expect(sent.single.sublist(0, 5), [
      40 * ratio,
      100 * ratio,
      300 * ratio,
      40 * ratio,
      'Search',
    ]);
    expect(sent.single[5], false);
    expect(sent.single[10], 'Email of the first admin');

    await tester.pump();
    expect(sent, hasLength(1), reason: 'nothing changed');
    semantics.dispose();
  }, semanticsEnabled: false);
}
