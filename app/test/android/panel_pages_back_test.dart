import 'package:factory_app/agent_view.dart' show AgentView;
import 'package:factory_app/android/window_back_host.dart';
import 'package:factory_app/extension_pane.dart' show ExtensionPane;
import 'package:factory_app/identity.dart' show isPhoneLayout;
import 'package:factory_app/layout.dart' show leaves;
import 'package:factory_app/mobile/extension_list.dart' show PhoneExtensionList;
import 'package:factory_app/mobile/header.dart' show HeaderButton;
import 'package:factory_app/mobile/panel_page.dart' show PhonePanelPage;
import 'package:factory_app/mobile/platform_policy.dart';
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

  testWidgets('Back from a checklist deep link leaves its conversation', (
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
    expect(_views(harness), [('a1', 'checklist')]);
    expect(await _swipe('startBackGesture', 0), isTrue);
    await _swipe('commitBackGesture');
    await pumpFrames(tester);
    expect(_page, findsNothing);
    expect(find.byType(PhoneShell), findsOneWidget);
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

  testWidgets('wide Back collapses first, then closes file and panel by age', (
    tester,
  ) async {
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

    await _back(tester);
    expect(expanded, findsNothing);
    expect(panel, findsOneWidget);
    expect(file, findsOneWidget);
    final collapse = layoutsSent(harness).single.setLayout;
    expect(collapse.hasFocus(), isTrue);
    expect(collapse.focus, isEmpty);
    expect(collapse.root, layout);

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
  });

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
