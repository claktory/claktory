import 'package:factory_app/agent_view.dart' show AgentView;
import 'package:factory_app/android/window_back_host.dart';
import 'package:factory_app/controls.dart' show GlyphButton;
import 'package:factory_app/extension_pane.dart' show ExtensionPane;
import 'package:factory_app/identity.dart' show isPhoneLayout;
import 'package:factory_app/layout.dart' show leaves;
import 'package:factory_app/mobile/extension_list.dart' show PhoneExtensionList;
import 'package:factory_app/mobile/header.dart' show HeaderButton;
import 'package:factory_app/mobile/panel_page.dart' show PhonePanelPage;
import 'package:factory_app/mobile/platform_policy.dart';
import 'package:factory_app/mobile/presentation.dart' show PhoneSheet;
import 'package:factory_app/open_place.dart';
import 'package:factory_app/panes.dart' show ExpandedPane;
import 'package:factory_app/phone.dart' show PhoneShell;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/rail.dart' show PhoneClaktories;
import 'package:factory_app/shell.dart';
import 'package:factory_app/usage_view.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import '../extensions_test.dart' show workspace;
import '../harness.dart';
import '../panes_test.dart' show layoutsSent, leaf, row, split, text;
import '../phone_sizes_test.dart' show loadGeist;
import 'support/channel_fakes.dart';

const _narrow = Size(799, 900);
const _wide = Size(1600, 900);
const _item = "Review tomorrow's outline";

class _Window extends StatelessWidget {
  const _Window();

  @override
  Widget build(BuildContext context) => AndroidWindowBackHost(
    window: 'panel-window',
    child: isPhoneLayout(context)
        ? const PhoneClaktories(shell: Shell(key: ValueKey('shown')))
        : const Shell(key: ValueKey('shown'), rail: SizedBox(width: 56)),
  );
}

Workspace _workspace({required bool usage}) {
  final state = workspace();
  final agent = state.agents.singleWhere((item) => item.id == 'a1');
  agent.checklistOpen = 1;
  agent.layout = usage
      ? split('side', row, [leaf('chat', 'chat'), leaf('usage', 'usage')])
      : leaf('chat', 'chat');
  return state;
}

ExtensionView _checklist() => ExtensionView(
  agentId: 'a1',
  extensionId: 'checklist',
  title: 'Checklist',
  checklist: Checklist(
    items: [
      ChecklistItem(
        id: 1,
        text: _item,
        owner: 'a1',
        status: ChecklistStatus.CHECKLIST_STATUS_OPEN,
      ),
    ],
  ),
);

Future<void> _resize(WidgetTester tester, Size size) async {
  tester.view.physicalSize = size;
  tester.view.display.size = size;
  await pumpFrames(tester);
}

final _page = find.byType(PhonePanelPage);
final _itemOnScreen = find.text(_item, findRichText: true);

Future<Harness> _show(
  WidgetTester tester, {
  Size size = _narrow,
  bool usage = false,
}) async {
  final harness = Harness(_workspace(usage: usage));
  harness.backend.appliesLayouts = true;
  await harness.show(tester, size: size, home: const _Window());
  harness.backend.extensionView.apply(_checklist());
  await pumpFrames(tester);
  expect(find.byType(PhoneShell), findsOneWidget);
  return harness;
}

Future<void> _openFromMenu(WidgetTester tester) async {
  await tester.tap(find.bySemanticsLabel(RegExp('^More options for ')));
  await pumpFrames(tester);
  final list = find.byType(PhoneExtensionList);
  expect(list, findsOneWidget);
  await tester.tap(find.descendant(of: list, matching: find.text('Checklist')));
  await pumpFrames(tester);
  expect(list, findsNothing);
  expect(_page, findsOneWidget);
  expect(_itemOnScreen, findsOneWidget);
}

Future<void> _back(WidgetTester tester) async {
  await sendNativeMethod(
    SystemChannels.navigation,
    const MethodCall('popRoute'),
  );
  await pumpFrames(tester);
}

Future<Object?> _swipe(String method, [double? progress]) => sendNativeMethod(
  SystemChannels.backGesture,
  MethodCall(
    method,
    progress == null
        ? null
        : {
            'touchOffset': [1.0, 300.0],
            'progress': progress,
            'swipeEdge': 0,
          },
  ),
);

List<(String, String)> _views(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasViewPanel())
      (message.viewPanel.agentId, message.viewPanel.extensionId),
];

void _expectNoSharedWrites(Harness harness) => expect(
  harness.backend.sent.where(
    (message) => message.hasOpenPanel() || message.hasSetLayout(),
  ),
  isEmpty,
);

void main() {
  setUpAll(loadGeist);
  setUp(() {
    PhonePlatformPolicy.debugAndroidPolicy = true;
    addTearDown(() => PhonePlatformPolicy.debugAndroidPolicy = false);
  });

  testWidgets('phone Back dismisses the IME, goal sheet, then checklist', (
    tester,
  ) async {
    final harness = await _show(tester, size: const Size(393, 852));
    await _openFromMenu(tester);
    expect(_views(harness), [('a1', 'checklist')]);
    final back = find.descendant(
      of: _page,
      matching: find.byWidgetPredicate(
        (w) => w is HeaderButton && w.label == 'Back',
      ),
    );
    expect(tester.getSize(back).width, greaterThanOrEqualTo(48));
    expect(tester.getSize(back).height, greaterThanOrEqualTo(48));

    await tester.tap(find.text('Add goal…'));
    await pumpFrames(tester);
    final sheet = find.text('Add a goal');
    expect(sheet, findsOneWidget);
    final field = find.byType(EditableText).hitTestable().last;
    const draft = 'Draft goal for next week';
    await tester.enterText(field, draft);
    tester.view.viewInsets = const FakeViewPadding(bottom: 300);
    await pumpFrames(tester);
    tester.testTextInput.log.clear();
    await _back(tester);
    expect(
      tester.testTextInput.log.map((call) => call.method),
      contains('TextInput.hide'),
    );
    expect(sheet, findsOneWidget);
    expect(_page, findsOneWidget);

    tester.view.resetViewInsets();
    await pumpFrames(tester);
    expect(await _swipe('startBackGesture', 0), isTrue);
    await _swipe('updateBackGestureProgress', 0.6);
    await _swipe('cancelBackGesture');
    await pumpFrames(tester);
    expect(sheet, findsOneWidget);
    expect(tester.widget<EditableText>(field).controller.text, draft);
    expect(await _swipe('startBackGesture', 0), isTrue);
    await _swipe('commitBackGesture');
    await pumpFrames(tester);
    expect(sheet, findsNothing);
    expect(_itemOnScreen, findsOneWidget);
    expect(_views(harness), [('a1', 'checklist')]);
    await _back(tester);
    expect(_page, findsNothing);
    expect(_views(harness), [('a1', 'checklist'), ('a1', '')]);
    _expectNoSharedWrites(harness);
  });

  testWidgets('phone Back dismisses Checklist More and Help one at a time', (
    tester,
  ) async {
    tester.platformDispatcher.textScaleFactorTestValue = 3.1;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    final harness = await _show(tester, size: const Size(320, 568));
    await openPhonePanel(tester, 'a1', 'checklist');
    final more = find
        .descendant(
          of: _page,
          matching: find.byWidgetPredicate(
            (widget) => widget is HeaderButton && widget.label == 'More',
          ),
        )
        .hitTestable();
    expect(more, findsOneWidget);
    expect(tester.getSize(more).width, greaterThanOrEqualTo(48));
    expect(tester.getSize(more).height, greaterThanOrEqualTo(48));

    Finder sheetText(String label) => find.descendant(
      of: find.byType(PhoneSheet),
      matching: find.text(label),
    );
    final help = sheetText('How to read the checklist').hitTestable();
    await tester.tap(more);
    await pumpFrames(tester);
    expect(help, findsOneWidget);
    await _back(tester);
    expect(help, findsNothing);
    expect(more, findsOneWidget);

    await tester.tap(more);
    await pumpFrames(tester);
    await tester.tap(help);
    await pumpFrames(tester);
    final legend = find.text('Open: Not started yet.');
    expect(legend, findsOneWidget);
    expect(await _swipe('startBackGesture', 0), isTrue);
    await _swipe('updateBackGestureProgress', 0.6);
    await _swipe('cancelBackGesture');
    await pumpFrames(tester);
    expect(legend, findsOneWidget);
    expect(await _swipe('startBackGesture', 0), isTrue);
    await _swipe('commitBackGesture');
    await pumpFrames(tester);
    expect(legend, findsNothing);
    expect(more, findsOneWidget);
    expect(_views(harness), [('a1', 'checklist')]);

    await tester.tap(more);
    await pumpFrames(tester);
    final add = sheetText('Add goal…').hitTestable();
    expect(add, findsOneWidget);
    await tester.tap(add);
    await pumpFrames(tester);
    final goal = find.text('Add a goal');
    expect(goal, findsOneWidget);
    await _back(tester);
    expect(goal, findsNothing);
    expect(more, findsOneWidget);
    await _back(tester);
    expect(_page, findsNothing);
    expect(_views(harness), [('a1', 'checklist'), ('a1', '')]);
    _expectNoSharedWrites(harness);
  });

  testWidgets(
    'phone Back returns from a Checklist item before leaving the panel',
    (tester) async {
      final harness = await _show(tester, size: const Size(393, 852));
      await openPhonePanel(tester, 'a1', 'checklist');
      await tester.tap(_itemOnScreen.hitTestable());
      await pumpFrames(tester);
      final detailBack = find.bySemanticsLabel('Back to the checklist');
      expect(detailBack.hitTestable(), findsOneWidget);
      expect(tester.getSize(detailBack).width, greaterThanOrEqualTo(48));
      expect(tester.getSize(detailBack).height, greaterThanOrEqualTo(48));

      expect(await _swipe('startBackGesture', 0), isTrue);
      await _swipe('updateBackGestureProgress', 0.6);
      await _swipe('cancelBackGesture');
      await pumpFrames(tester);
      expect(detailBack, findsOneWidget);
      expect(_views(harness), [('a1', 'checklist')]);

      expect(await _swipe('startBackGesture', 0), isTrue);
      await _swipe('commitBackGesture');
      await pumpFrames(tester);
      expect(detailBack, findsNothing);
      expect(_itemOnScreen, findsOneWidget);
      expect(_page, findsOneWidget);
      expect(_views(harness), [('a1', 'checklist')]);
      await _back(tester);
      expect(_page, findsNothing);
      expect(_views(harness), [('a1', 'checklist'), ('a1', '')]);
      _expectNoSharedWrites(harness);
    },
  );

  testWidgets('Back from a checklist deep link returns through the list', (
    tester,
  ) async {
    final harness = await _show(tester, size: const Size(852, 393));
    openTarget(tester.element(find.byType(AgentView)), const OpenItem('a1', 1));
    await pumpFrames(tester);
    expect(_page, findsOneWidget);
    expect(_itemOnScreen, findsOneWidget);
    expect(harness.backend.highlights.pointedAt.value?.keys, [
      'checklist_item:a1#1',
    ]);
    final detailBack = find.bySemanticsLabel('Back to the checklist');
    expect(detailBack, findsOneWidget);
    expect(_views(harness), [('a1', 'checklist')]);

    expect(await _swipe('startBackGesture', 0), isTrue);
    await _swipe('commitBackGesture');
    await pumpFrames(tester);
    expect(detailBack, findsNothing);
    expect(_page, findsOneWidget);
    expect(_itemOnScreen, findsOneWidget);
    expect(_views(harness), [('a1', 'checklist')]);

    expect(await _swipe('startBackGesture', 0), isTrue);
    await _swipe('commitBackGesture');
    await pumpFrames(tester);
    expect(_page, findsNothing);
    expect(find.byType(AgentView), findsOneWidget);
    expect(_views(harness), [('a1', 'checklist'), ('a1', '')]);
    _expectNoSharedWrites(harness);
  });

  testWidgets('widening drops a local panel without retargeting Back', (
    tester,
  ) async {
    final harness = await _show(tester, usage: true);
    await openPhonePanel(tester, 'a1', 'checklist');
    expect(_page, findsOneWidget);
    expect(_itemOnScreen, findsOneWidget);
    expect(await _swipe('startBackGesture', 0), isTrue);
    await _resize(tester, _wide);
    expect(_page, findsNothing);
    expect(find.byType(UsageView), findsOneWidget);
    expect(_views(harness), [('a1', 'checklist'), ('a1', '')]);
    await _swipe('commitBackGesture');
    await pumpFrames(tester);
    expect(find.byType(UsageView), findsOneWidget);
    _expectNoSharedWrites(harness);

    expect(await _swipe('startBackGesture', 0), isTrue);
    await _resize(tester, _narrow);
    await _swipe('commitBackGesture');
    await pumpFrames(tester);
    expect(find.byType(PhoneShell), findsOneWidget);
    expect(_page, findsNothing);
    expect(_views(harness), [('a1', 'checklist'), ('a1', '')]);
    _expectNoSharedWrites(harness);

    await _resize(tester, _wide);
    expect(find.byType(UsageView), findsOneWidget);
    await _back(tester);
    expect(find.byType(UsageView), findsNothing);
    expect(harness.backend.sent.where((m) => m.hasSetLayout()), hasLength(1));
  });

  testWidgets('wide item Back does not collapse Checklist or cross its split', (
    tester,
  ) async {
    const inPlace = Size(840, 900);
    final state = _workspace(usage: false);
    final agent = state.agents.singleWhere((item) => item.id == 'a1');
    agent.layout = split('side', row, [
      leaf('chat', 'chat'),
      leaf('checklist-pane', 'extension', 'checklist'),
    ]);
    agent.layoutFocus = 'checklist-pane';
    final harness = Harness(state)..backend.appliesLayouts = true;
    await harness.show(tester, size: inPlace, home: const _Window());
    harness.backend.extensionView.apply(_checklist());
    await pumpFrames(tester);
    final expanded = find.byType(ExpandedPane);
    final detailBack = find.bySemanticsLabel('Back to the checklist');
    final splitClose = find.bySemanticsLabel('Close #1');
    expect(expanded, findsOneWidget);
    await tester.tap(_itemOnScreen.hitTestable());
    await pumpFrames(tester);
    expect(detailBack.hitTestable(), findsOneWidget);
    expect(splitClose, findsNothing);

    expect(await _swipe('startBackGesture', 0), isTrue);
    await _resize(tester, _wide);
    expect(detailBack, findsNothing);
    expect(splitClose.hitTestable(), findsOneWidget);
    await _swipe('commitBackGesture');
    await pumpFrames(tester);
    expect(expanded, findsOneWidget);
    expect(splitClose.hitTestable(), findsOneWidget);
    _expectNoSharedWrites(harness);

    await _resize(tester, inPlace);
    expect(detailBack.hitTestable(), findsOneWidget);
    await _back(tester);
    expect(detailBack, findsNothing);
    expect(_itemOnScreen, findsOneWidget);
    expect(expanded, findsOneWidget);
    _expectNoSharedWrites(harness);
    await _back(tester);
    expect(expanded, findsNothing);
    expect(layoutsSent(harness).single.setLayout.focus, isEmpty);
    expect(_views(harness), isEmpty);
  });

  testWidgets(
    'wide Back dismisses Checklist help before collapsing or closing',
    (tester) async {
      const path = '/w/outline.txt';
      const body = 'A shared document beside the checklist';
      final state = _workspace(usage: false);
      final agent = state.agents.singleWhere((item) => item.id == 'a1');
      final layout = split('side', row, [
        leaf('chat', 'chat'),
        leaf('file', 'text', path)..leaf.openedMs = Int64(2),
        leaf('checklist-pane', 'extension', 'checklist')
          ..leaf.openedMs = Int64(1),
      ]);
      agent.layout = layout;
      agent.layoutFocus = 'checklist-pane';
      final harness = Harness(state)..backend.appliesLayouts = true;
      harness.backend.files[path] = text(path, body);
      await harness.show(tester, size: _wide, home: const _Window());
      harness.backend.extensionView.apply(_checklist());
      await pumpFrames(tester);
      final expanded = find.byType(ExpandedPane);
      final panel = find.byType(ExtensionPane);
      final file = find.text(body, findRichText: true);
      expect(
        find.descendant(of: expanded, matching: _itemOnScreen),
        findsOneWidget,
      );

      Finder glyph(String label) => find.byWidgetPredicate(
        (widget) => widget is GlyphButton && widget.label == label,
      );
      void expectTarget(Finder target) {
        expect(target, findsOneWidget);
        expect(tester.getSize(target).width, greaterThanOrEqualTo(48));
        expect(tester.getSize(target).height, greaterThanOrEqualTo(48));
      }

      final help = glyph('How to read the checklist').hitTestable();
      expectTarget(help);
      await tester.tap(help);
      await pumpFrames(tester);
      final legend = find.text('Open: Not started yet.');
      expect(legend, findsOneWidget);
      expect(await _swipe('startBackGesture', 0), isTrue);
      await _swipe('updateBackGestureProgress', 0.6);
      await _swipe('cancelBackGesture');
      await pumpFrames(tester);
      expect(legend, findsOneWidget);
      expect(layoutsSent(harness), isEmpty);
      expect(await _swipe('startBackGesture', 0), isTrue);
      await _swipe('commitBackGesture');
      await pumpFrames(tester);
      expect(legend, findsNothing);
      expect(expanded, findsOneWidget);
      expect(layoutsSent(harness), isEmpty);

      await _back(tester);
      expect(expanded, findsNothing);
      expect(panel, findsOneWidget);
      expect(file, findsOneWidget);
      final collapse = layoutsSent(harness).single.setLayout;
      expect(collapse.hasFocus(), isTrue);
      expect(collapse.focus, isEmpty);
      expect(collapse.root, layout);
      expectTarget(glyph('Expand Checklist').hitTestable());
      expectTarget(
        find.descendant(
          of: find.byKey(const ValueKey('pane-checklist-pane')),
          matching: glyph('Close').hitTestable(),
        ),
      );

      await _back(tester);
      expect(file, findsNothing);
      expect(_itemOnScreen, findsOneWidget);
      expect(
        leaves(layoutsSent(harness).last.setLayout.root).map((leaf) => leaf.id),
        ['chat', 'checklist-pane'],
      );
      await _back(tester);
      expect(panel, findsNothing);
      expect(find.byType(AgentView), findsOneWidget);
      expect(layoutsSent(harness), hasLength(3));
      expect(_views(harness), isEmpty);
    },
  );

  testWidgets('a saved panel is shown wide but never opens a phone page', (
    tester,
  ) async {
    final harness = await _show(tester);
    expect(_itemOnScreen, findsNothing);
    final remote = _workspace(usage: false);
    remote.agents.singleWhere((item) => item.id == 'a1').layout = split(
      'side',
      row,
      [leaf('chat', 'chat'), leaf('checklist-pane', 'extension', 'checklist')],
    );
    await harness.apply(tester, remote);
    await pumpFrames(tester);
    expect(_page, findsNothing);
    expect(_itemOnScreen, findsNothing);

    await _resize(tester, _wide);
    expect(find.byType(PhoneShell), findsNothing);
    expect(
      find.descendant(of: find.byType(ExtensionPane), matching: _itemOnScreen),
      findsOneWidget,
    );

    await _resize(tester, _narrow);
    expect(find.byType(PhoneShell), findsOneWidget);
    expect(_page, findsNothing);
    expect(_itemOnScreen, findsNothing);
    await tester.tap(find.bySemanticsLabel(RegExp('^More options for ')));
    await pumpFrames(tester);
    final list = find.byType(PhoneExtensionList);
    expect(list, findsOneWidget);
    expect(
      find.descendant(of: list, matching: find.text('Checklist')),
      findsOneWidget,
    );
    expect(
      find.descendant(of: list, matching: find.text('Files')),
      findsNothing,
    );
    await _back(tester);
    expect(list, findsNothing);
    expect(_page, findsNothing);
    expect(_views(harness), isEmpty);
    _expectNoSharedWrites(harness);
  });
}
