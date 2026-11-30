// Where the Windows window draws its title bar in, the app's caption buttons
// sit at the window's top right, and the band under them (the agent's
// header, a page in the conversation's place, an expanded pane's band)
// keeps what's in it clear of them while its color runs on underneath.
import 'package:factory_app/controls.dart' show Button, Pressable;
import 'package:factory_app/identity.dart';
import 'package:factory_app/layout.dart' hide find;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:factory_app/windows_caption.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'extensions_test.dart' show workspace;
import 'harness.dart';

const _caption = MethodChannel('factory/window/caption');
const _size = Size(1400, 900);

/// The window answers that it draws its title bar in ([integrated]) or
/// leaves Windows' own.
void _window(bool integrated) {
  forgetCaptionWindow();
  addTearDown(forgetCaptionWindow);
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  messenger.setMockMethodCallHandler(
    _caption,
    (call) async => call.method == 'titleBar'
        ? (integrated ? 'integrated' : 'native')
        : null,
  );
  addTearDown(() => messenger.setMockMethodCallHandler(_caption, null));
}

Future<Harness> _show(
  WidgetTester tester, {
  required bool integrated,
  AppPage page = AppPage.agent,
  Workspace? snapshot,
}) async {
  _window(integrated);
  final harness = Harness(snapshot ?? workspace())
    ..backend.appliesLayouts = true;
  harness.page.value = page;
  await harness.show(tester, size: _size);
  await settle(tester);
  await settle(tester);
  return harness;
}

/// The right edge of the rightmost control in the title bar's band.
double _rightmostControl(WidgetTester tester) {
  final buttons = find.byType(CaptionButtons);
  var right = 0.0;
  final controls = [
    ...find.byType(Pressable).evaluate(),
    ...find.byType(Button).evaluate(),
  ];
  for (final element in controls) {
    if (find
        .descendant(of: buttons, matching: find.byWidget(element.widget))
        .evaluate()
        .isNotEmpty) {
      continue;
    }
    final box = element.renderObject as RenderBox?;
    if (box == null || !box.hasSize || !box.attached) continue;
    final rect = box.localToGlobal(Offset.zero) & box.size;
    if (rect.top >= titleBarHeight || rect.width == 0) continue;
    if (rect.right > right) right = rect.right;
  }
  return right;
}

/// Where the caption buttons start: the window's right less three buttons.
const _buttonsLeft = 1400 - 3 * captionButtonWidth;

void main() {
  final windows = TargetPlatformVariant.only(TargetPlatform.windows);

  testWidgets('the caption buttons draw at the top right only when the '
      'window says it draws its title bar in', (tester) async {
    await _show(tester, integrated: true);
    final drawn = tester.getRect(find.byType(CaptionButtons));
    expect(drawn.left, _buttonsLeft);
    expect(drawn.top, 0);
  }, variant: windows);

  testWidgets("the agent's header keeps its controls clear of the caption "
      'buttons', (tester) async {
    await _show(tester, integrated: false);
    expect(_rightmostControl(tester), greaterThan(_buttonsLeft));
    await tester.pumpWidget(const SizedBox());
    await _show(tester, integrated: true);
    expect(
      _rightmostControl(tester),
      lessThanOrEqualTo(_buttonsLeft - Space.m),
    );
  }, variant: windows);

  testWidgets("a page in the conversation's place keeps Done clear of them", (
    tester,
  ) async {
    await _show(tester, integrated: false, page: AppPage.settings);
    expect(_rightmostControl(tester), greaterThan(_buttonsLeft));
    await tester.pumpWidget(const SizedBox());
    await _show(tester, integrated: true, page: AppPage.settings);
    expect(
      _rightmostControl(tester),
      lessThanOrEqualTo(_buttonsLeft - Space.m),
    );
  }, variant: windows);

  testWidgets("an expanded pane's band keeps its chips clear of them", (
    tester,
  ) async {
    Workspace expanded() {
      final snapshot = workspace();
      snapshot.agents.firstWhere((agent) => agent.id == 'a1')
        ..layout = ViewNode(
          id: 'row',
          split: ViewSplit(
            axis: ViewAxis.VIEW_AXIS_ROW,
            children: [
              ViewNode(
                id: 'chat',
                leaf: ViewLeaf(kind: chatKind),
              ),
              ViewNode(
                id: 'file',
                leaf: ViewLeaf(kind: 'text', path: '/notes.md'),
              ),
            ],
          ),
        )
        ..layoutFocus = 'file';
      return snapshot;
    }

    await _show(tester, integrated: false, snapshot: expanded());
    expect(_rightmostControl(tester), greaterThan(_buttonsLeft));
    await tester.pumpWidget(const SizedBox());
    await _show(tester, integrated: true, snapshot: expanded());
    expect(
      _rightmostControl(tester),
      lessThanOrEqualTo(_buttonsLeft - Space.m),
    );
  }, variant: windows);
}
