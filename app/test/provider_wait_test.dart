// Needs you's item for the agents and chats waiting on a
// provider's usage limit or credit, one per provider, with the ways
// forward the waiters have: Continue on another provider for all of them
// (the count asked, expected_others sent), a usage reset, Try now, Sign
// in… when there's no other provider. On a Mac and on a phone.
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/inbox.dart';
import 'package:factory_app/mobile/needs_you_phone.dart' show phoneThumbDockKey;
import 'package:factory_app/name_role_line.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/provider_wait_card.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'app_test.dart' show builder, workspace;
import 'harness.dart';

const _said = 'Waiting for your Claude usage to reset at Fri 18:00';

ProviderWait _wait({bool credit = false}) => ProviderWait(
  providerId: 'anthropic',
  providerName: 'Claude',
  credit: credit,
  untilMs: Int64(credit ? 0 : 1795000000000),
  agentIds: ['a1', 'a2'],
  title: 'Claude usage limit reached',
  text: 'Builder and Kai wait until it resets at Fri 18:00.',
);

Agent _waiting(String id, String name) => builder()
  ..id = id
  ..name = name
  ..usageWait = _said
  ..usageWaitUntilMs = Int64(1795000000000)
  ..characterMood = CharacterMood.CHARACTER_MOOD_ASLEEP;

Workspace _snapshot({
  UsageWaitAlternative? alternative,
  bool noOtherProvider = false,
  List<UsageReset> resets = const [],
}) {
  final first = _waiting('a1', 'Builder')
    ..usageWaitNoOtherProvider = noOtherProvider;
  if (alternative != null) first.usageWaitAlternative = alternative;
  final snapshot = workspace(
    agents: [first, _waiting('a2', 'Kai')],
    selected: '',
  );
  snapshot.providers.first.accounts.add(
    Account(
      id: 'acc1',
      label: 'me@example.com',
      plan: 'Claude Max',
      usage: ProviderUsage(resets: resets),
    ),
  );
  snapshot.providerWaits.add(_wait());
  return snapshot;
}

final _openRouter = UsageWaitAlternative(
  providerName: 'OpenRouter',
  model: 'openrouter/anthropic/claude-opus-4.8',
  modelName: 'Claude Opus 4.8',
  sameModel: true,
  effort: 'high',
  othersWaiting: 1,
);

Future<Harness> _open(
  WidgetTester tester,
  Workspace snapshot, {
  Size size = const Size(1200, 900),
}) async {
  final harness = Harness(snapshot);
  await harness.show(tester, size: size);
  await settle(tester);
  harness.page.value = AppPage.inbox;
  await settle(tester);
  // Its head: the provider, then what it's about, quietly; who waits under
  // it.
  expect(
    find.byWidgetPredicate(
      (w) => w is NameRoleLine && w.name == 'Claude' && w.role == 'usage limit',
    ),
    findsOneWidget,
  );
  await _tap(tester, 'Builder and Kai wait until it resets at Fri 18:00.');
  // On an iPhone it opens alone, over the list: in once it's slid.
  await settle(tester);
  expect(find.byType(ProviderWaitCard), findsOneWidget);
  return harness;
}

/// Taps [label], scrolled into view first.
Future<void> _tap(WidgetTester tester, String label) async {
  await tester.ensureVisible(find.text(label).last);
  await settle(tester);
  await tester.tap(find.text(label).last);
  await settle(tester);
}

void main() {
  test('one item per provider waited on, counted once', () {
    final snapshot = _snapshot();
    snapshot.providerWaits.add(
      ProviderWait(
        providerId: 'openrouter',
        providerName: 'OpenRouter',
        credit: true,
        agentIds: ['a2'],
        title: 'OpenRouter is out of credit',
      ),
    );
    final items = [
      for (final item in needsYouItems(snapshot))
        if (item.kind == NeedsYouKind.providerWait) item.key,
    ];
    expect(items, ['usage:anthropic', 'usage:openrouter']);
    expect(needsYouCount(snapshot), 2);
  });

  testWidgets('Continue on OpenRouter asks whether both go, and sends the '
      'count it showed', (tester) async {
    final harness = await _open(tester, _snapshot(alternative: _openRouter));
    expect(
      find.text('Builder and Kai wait until it resets at Fri 18:00.'),
      findsOneWidget,
    );
    await _tap(tester, 'Continue on OpenRouter');
    expect(
      find.text('OpenRouter charges you for what they use there.'),
      findsOneWidget,
    );
    expect(find.text('Only Builder'), findsNothing, reason: 'all, or none');
    expect(
      harness.backend.sent.where((m) => m.hasContinueOnAlternative()),
      isEmpty,
    );
    await _tap(tester, 'Both');
    final asked = harness.last.continueOnAlternative;
    expect(asked.agentId, 'a1');
    expect(asked.allWaiting, isTrue);
    expect(asked.expectedOthers, 1);
  });

  testWidgets('Try now asks again with the first waiter', (tester) async {
    final harness = await _open(tester, _snapshot());
    expect(find.text('Continue on OpenRouter'), findsNothing);
    await _tap(tester, 'Try now');
    expect(harness.last.tryAgainNow.agentId, 'a1');
  });

  testWidgets('a usage reset the account has is a button that asks first', (
    tester,
  ) async {
    await _open(
      tester,
      _snapshot(
        resets: [
          UsageReset(id: 'r5', label: '5-hour reset', left: 1, usable: true),
          UsageReset(id: 'rx', label: 'Weekly reset', left: 0, usable: true),
        ],
      ),
    );
    expect(find.text('Use 5-hour reset…'), findsOneWidget);
    expect(
      find.textContaining('eekly reset'),
      findsNothing,
      reason: 'none left',
    );
    await _tap(tester, 'Use 5-hour reset…');
    expect(find.byType(ProviderWaitCard), findsOneWidget);
    expect(find.textContaining('5-hour reset'), findsWidgets);
  });

  testWidgets('with no other provider, Sign in… opens Providers', (
    tester,
  ) async {
    final harness = await _open(tester, _snapshot(noOtherProvider: true));
    expect(
      find.text(
        'Sign in to another provider, such as OpenRouter, to carry on '
        'now.',
      ),
      findsOneWidget,
    );
    await _tap(tester, 'Sign in…');
    expect(harness.page.value, AppPage.settings);
  });

  testWidgets('once no one waits, it says they carry on', (tester) async {
    final harness = await _open(tester, _snapshot());
    final done = _snapshot()..providerWaits.clear();
    await harness.apply(tester, done);
    await settle(tester);
    expect(find.byType(ProviderWaitCard), findsNothing);
  });

  Button button(WidgetTester tester, String label) => tester.widget<Button>(
    find.ancestor(of: find.text(label), matching: find.byType(Button)).first,
  );

  testWidgets('on a Mac the yes is last, at the trailing edge, the other '
      'ways before it, filled', (tester) async {
    await _open(
      tester,
      _snapshot(
        // Short names, so the three fit a line in the tests' wide font.
        alternative: UsageWaitAlternative(
          providerName: 'Zed',
          model: 'zed/m',
          modelName: 'M',
          othersWaiting: 1,
        ),
        resets: [UsageReset(id: 'r5', label: '5h', left: 1, usable: true)],
      ),
    );
    Rect box(String label) => tester.getRect(
      find.ancestor(of: find.text(label), matching: find.byType(Button)).first,
    );
    final tryNow = box('Try now');
    final reset = box('Use 5h…');
    final yes = box('Continue on Zed');
    // ignore: avoid_print
    expect(tryNow.top, reset.top, reason: 'one row');
    expect(reset.top, yes.top, reason: 'one row');
    expect(tryNow.right, lessThan(reset.left));
    expect(reset.right, lessThan(yes.left), reason: 'the yes last');
    expect(button(tester, 'Continue on Zed').primary, isTrue);
    for (final label in ['Try now', 'Use 5h…']) {
      expect(button(tester, label).filled, isTrue, reason: label);
      expect(button(tester, label).primary, isFalse, reason: label);
    }
    final card = tester.getRect(find.byType(ProviderWaitCard));
    expect(yes.right, moreOrLessEquals(card.right, epsilon: 1));
  });

  testWidgets('with no other provider, the reset is the yes and Sign in… a '
      'filled way before it', (tester) async {
    await _open(
      tester,
      _snapshot(
        noOtherProvider: true,
        resets: [
          UsageReset(id: 'rw', label: 'Weekly reset', left: 1, usable: true),
        ],
      ),
    );
    expect(button(tester, 'Use weekly reset…').primary, isTrue);
    expect(button(tester, 'Sign in…').filled, isTrue);
    expect(
      tester.getRect(find.text('Sign in…')).left,
      lessThan(tester.getRect(find.text('Use weekly reset…')).left),
    );
  });

  Finder inDock(String label) => find.descendant(
    of: find.byKey(phoneThumbDockKey),
    matching: find.text(label),
  );
  Finder inCard(String label) => find.descendant(
    of: find.byType(ProviderWaitCard),
    matching: find.text(label),
  );

  testWidgets('on an iPhone the yes is at the foot, under the thumb; the '
      'reset is a full-width button in the page', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = await _open(
      tester,
      _snapshot(
        alternative: _openRouter,
        resets: [
          UsageReset(id: 'r5', label: '5-hour reset', left: 1, usable: true),
        ],
      ),
      size: const Size(390, 844),
    );
    final card = tester.getRect(find.byType(ProviderWaitCard));
    final reset = tester.getRect(
      find.ancestor(
        of: inCard('Use 5-hour reset…'),
        matching: find.byType(Button),
      ),
    );
    expect(reset.width, moreOrLessEquals(card.width, epsilon: 1));
    expect(reset.height, greaterThanOrEqualTo(50));
    expect(inDock('Continue on OpenRouter'), findsOneWidget);
    expect(inCard('Continue on OpenRouter'), findsNothing);
    // Try now is the foot's too, never a second copy in the card.
    expect(inCard('Try now'), findsNothing);
    await tester.tap(inDock('Continue on OpenRouter'));
    await settle(tester);
    await _tap(tester, 'Both');
    expect(harness.last.continueOnAlternative.allWaiting, isTrue);
  });

  testWidgets('on an iPhone with no other provider, the reset is the yes at '
      'the foot; Sign in… is in the page', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    await _open(
      tester,
      _snapshot(
        noOtherProvider: true,
        resets: [
          UsageReset(id: 'rw', label: 'Weekly reset', left: 1, usable: true),
        ],
      ),
      size: const Size(390, 844),
    );
    expect(inDock('Use weekly reset…'), findsOneWidget);
    expect(inCard('Use weekly reset…'), findsNothing);
    final card = tester.getRect(find.byType(ProviderWaitCard));
    final signIn = tester.getRect(
      find.ancestor(of: inCard('Sign in…'), matching: find.byType(Button)),
    );
    expect(signIn.width, moreOrLessEquals(card.width, epsilon: 1));
  });

  testWidgets('on an iPhone SE at the largest text it fits, buttons under '
      'the words', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    tester.platformDispatcher.textScaleFactorTestValue = 2;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await _open(
      tester,
      _snapshot(
        alternative: _openRouter,
        resets: [
          UsageReset(id: 'r5', label: '5-hour reset', left: 1, usable: true),
        ],
      ),
      size: const Size(320, 568),
    );
    expect(tester.takeException(), isNull);
    for (final label in ['Continue on OpenRouter', 'Use 5-hour reset…']) {
      final rect = tester.getRect(find.text(label));
      expect(rect.right, lessThanOrEqualTo(320), reason: label);
    }
  });
}
