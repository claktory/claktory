// The account page's requests (deleting the account, removing a Claktory or
// a device on claktory.com/account, with web approval on): the Claktory
// only rings the bell, Needs you lists one item per request, and its card
// fetches the request itself, leads with the action in Claktory's words,
// names its yes as the action, in danger, and allows only after the owner
// authenticates, then this Claktory vouches. An action this version doesn't
// know gets only Don't allow; a web request is never a join's card.
import 'package:factory_app/account_join.dart'
    show DeviceJoinApprovals, forgetSettledJoins;
import 'package:factory_app/account_page_approval.dart';
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/device_account.dart'
    show AccountServiceError, DeviceAccount;
import 'package:factory_app/device_approval.dart';
import 'package:factory_app/inbox.dart' show NeedsYouKind, needsYouItems;
import 'package:factory_app/needs_you_focus.dart' show FocusSession;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'account_join_test.dart' as join show MacAccountService, vouchedMac;
import 'harness.dart';

Map<String, Object?> _json({
  String id = 'web-1',
  String action = 'remove_claktory',
  String name = 'Studio',
  String state = 'waiting',
  String answeredBy = '',
  bool mayApprove = true,
  int expiresIn = 530,
  String fingerprint = '7f3a9c01d2e4b5a6',
}) => {
  'id': id,
  'kind': 'web',
  'action': action,
  'state': state,
  'started': 1000000,
  'expires_in': expiresIn,
  'seen': {'ip': '203.0.113.4', 'network': 'Fastweb', 'place': 'Rome, Italy'},
  'says': {'name': name},
  'fingerprint': fingerprint,
  'may_approve': mayApprove,
  if (answeredBy.isNotEmpty) 'answered_by': answeredBy,
};

class _FakePages implements PageApprovals {
  _FakePages(this.listed);

  List<Map<String, Object?>> listed;
  @override
  bool signedIn = true;
  @override
  final ValueNotifier<int> changes = ValueNotifier(0);
  @override
  String email = 'matt@example.com';
  var looked = 0;
  final decided = <(String, Map<String, Object?>)>[];
  Object? refuse;

  @override
  Future<List<PageRequest>> requests() async {
    looked++;
    return [for (final json in listed) PageRequest.fromJson(json)];
  }

  @override
  Future<void> decide(String id, Map<String, Object?> decision) async {
    decided.add((id, decision));
    if (refuse case final error?) throw error;
  }
}

class _FakeApprover implements DeviceApprover {
  final reasons = <String>[];
  OwnerAuthFailure? refuse;
  List<ClientMessage>? sentWhenAsked;
  Harness? harness;

  @override
  Future<void> confirmOwner({required String reason}) async {
    reasons.add(reason);
    sentWhenAsked = [...?harness?.backend.sent];
    if (refuse case final reason?) throw OwnerNotAuthenticated(reason);
  }

  @override
  Future<String> approveMove({
    required DeviceAccount account,
    required String requestId,
    required String accountId,
    required String sourceClaktoryId,
    required String endpoint,
    required String fingerprint,
    required int iat,
    required int exp,
    required String reason,
  }) => throw UnimplementedError('The account page signs nothing.');
}

Workspace _workspace({
  List<AccountPageApproval>? waiting,
  List<String> joins = const [],
}) => Workspace(
  settings: Settings(name: 'Studio'),
  account: ClaktoryAccount(
    state: ClaktoryAccountState.CLAKTORY_ACCOUNT_STATE_SIGNED_IN,
    email: 'matt@example.com',
    authorizationsWaiting: joins,
    pageApprovalsWaiting:
        waiting ??
        [AccountPageApproval(id: 'web-1', action: 'remove_claktory')],
  ),
);

Finder _button(String label) => find.widgetWithText(Button, label);

void main() {
  late _FakeApprover approver;
  setUp(() {
    approver = _FakeApprover();
    deviceApprover = approver;
    forgetSettledPageRequests();
    forgetSettledJoins();
  });

  Future<Harness> show(
    WidgetTester tester,
    PageApprovals pages, {
    Workspace? workspace,
    DeviceAccount? account,
  }) async {
    final harness = Harness(workspace ?? _workspace(), account: account)
      ..backend.allowedWord = 'word.sig';
    approver.harness = harness;
    await harness.show(
      tester,
      home: SingleChildScrollView(
        child: SizedBox(
          width: 600,
          child: AccountPageCard(
            id: 'web-1',
            approvals: pages,
            interval: const Duration(seconds: 1),
          ),
        ),
      ),
    );
    await settle(tester);
    return harness;
  }

  testWidgets('the card leads with the action, then where it was asked; '
      "Don't allow is the default and the yes is named as the action; "
      'nothing is sent until a tap', (tester) async {
    final pages = _FakePages([_json()]);
    final harness = await show(tester, pages);
    expect(find.text('Remove Studio from your account?'), findsOneWidget);
    expect(
      find.text('Asked on claktory.com/account from Rome, Italy · Fastweb'),
      findsOneWidget,
    );
    expect(find.text('203.0.113.4'), findsOneWidget);
    expect(find.textContaining('8 min left'), findsOneWidget);
    expect(find.text('For support: 7F3A 9C01 D2E4 B5A6'), findsOneWidget);
    expect(
      find.text("If you didn't ask for this, choose Don't allow."),
      findsOneWidget,
    );
    expect(
      tester.getTopLeft(find.byKey(const ValueKey('page-heading'))).dy,
      lessThan(tester.getTopLeft(find.text('203.0.113.4')).dy),
    );
    final no = tester.widget<Button>(_button("Don't allow"));
    expect(no.primary, isTrue);
    final yes = tester.widget<Button>(_button('Remove Studio'));
    expect(yes.danger, isTrue);
    expect(yes.primary, isFalse);
    expect(harness.backend.sent, isEmpty);
    expect(approver.reasons, isEmpty);
    expect(pages.decided, isEmpty);
  });

  testWidgets('Delete account: the action in its words', (tester) async {
    final pages = _FakePages([_json(action: 'delete_account', name: '')]);
    await show(
      tester,
      pages,
      workspace: _workspace(
        waiting: [AccountPageApproval(id: 'web-1', action: 'delete_account')],
      ),
    );
    expect(find.text('Delete your Claktory account?'), findsOneWidget);
    expect(
      find.text(
        'Your account and everything linked to it are deleted right away. '
        "This can't be undone.",
      ),
      findsOneWidget,
    );
    expect(_button('Delete account'), findsOneWidget);
  });

  testWidgets('Allow: the owner authenticates first, then this Claktory '
      'vouches, and the decision goes with the fingerprint and its word', (
    tester,
  ) async {
    final pages = _FakePages([_json(action: 'delete_account', name: '')]);
    final harness = await show(
      tester,
      pages,
      workspace: _workspace(
        waiting: [AccountPageApproval(id: 'web-1', action: 'delete_account')],
      ),
    );
    await tester.tap(_button('Delete account'));
    await settle(tester);
    expect(approver.reasons.single, 'approve deleting your Claktory account');
    // Nothing asked of the Claktory before the owner said yes.
    expect(approver.sentWhenAsked, isEmpty);
    expect(harness.last.proveAllowedDevice.requestId, 'web-1');
    final (id, decision) = pages.decided.single;
    expect(id, 'web-1');
    expect(decision, {
      'approve': true,
      'fingerprint': '7f3a9c01d2e4b5a6',
      'allowed': 'word.sig',
    });
    expect(find.text('Your account is being deleted.'), findsOneWidget);
    expect(_button('Delete account'), findsNothing);
    expect(
      needsYouItems(_workspace())
          .where((i) => i.kind == NeedsYouKind.accountPage),
      isEmpty,
      reason: 'answered here, Needs you lists it no longer',
    );
  });

  testWidgets('the owner cancels or fails: nothing asked of the Claktory, '
      'nothing decided', (tester) async {
    final pages = _FakePages([_json()]);
    approver.refuse = OwnerAuthFailure.cancelled;
    final harness = await show(tester, pages);
    final allow = find.byWidgetPredicate(
      (w) => w is Button && w.label.startsWith('Remove '),
    );
    await tester.tap(allow);
    await settle(tester);
    expect(harness.backend.sent, isEmpty);
    expect(pages.decided, isEmpty);
    expect(allow, findsOneWidget);
    approver.refuse = OwnerAuthFailure.failed;
    await tester.tap(allow);
    await settle(tester);
    expect(
      find.text(
        "This device couldn't confirm it's you, so nothing was allowed.",
      ),
      findsOneWidget,
    );
    expect(harness.backend.sent, isEmpty);
    expect(pages.decided, isEmpty);
  });

  testWidgets("Don't allow sends only the fingerprint, with no owner prompt", (
    tester,
  ) async {
    final pages = _FakePages([_json()]);
    final harness = await show(tester, pages);
    await tester.tap(_button("Don't allow"));
    await settle(tester);
    expect(pages.decided.single.$2, {
      'approve': false,
      'fingerprint': '7f3a9c01d2e4b5a6',
    });
    expect(approver.reasons, isEmpty);
    expect(harness.backend.sent, isEmpty);
    expect(find.text('Not allowed. Nothing changed.'), findsOneWidget);
  });

  testWidgets("an action this version doesn't know: no yes, only Don't "
      'allow, and it says why', (tester) async {
    final pages = _FakePages([_json(action: 'transfer_account')]);
    await show(
      tester,
      pages,
      workspace: _workspace(
        waiting: [AccountPageApproval(id: 'web-1', action: 'transfer_account')],
      ),
    );
    expect(
      find.byWidgetPredicate(
        (w) => w is Button && w.label != "Don't allow" && w.danger,
      ),
      findsNothing,
    );
    expect(find.byType(Button), findsOneWidget);
    expect(_button("Don't allow"), findsOneWidget);
    expect(find.byKey(const ValueKey('page-why-not')), findsOneWidget);
    expect(find.textContaining('Studio'), findsNothing);
  });

  testWidgets("a device that didn't sign in with its email can't allow: it's "
      'offered the sign-in, and can say no', (tester) async {
    await show(tester, _FakePages([_json(mayApprove: false)]));
    expect(
      find.byWidgetPredicate(
        (w) => w is Button && w.label.startsWith('Remove '),
      ),
      findsNothing,
    );
    expect(_button('Sign in with email…'), findsOneWidget);
    expect(_button("Don't allow"), findsOneWidget);
    expect(find.byKey(const ValueKey('page-why-not')), findsOneWidget);
  });

  testWidgets('what it asks changed: nothing decided, it says to look again '
      'and fetches it again', (tester) async {
    final pages = _FakePages([_json()])
      ..refuse = const AccountServiceError(409, 'fingerprint_changed', '');
    await show(tester, pages);
    final looked = pages.looked;
    pages.listed = [_json(name: 'Lab', fingerprint: '0123456789abcdef')];
    await tester.tap(
      find.byWidgetPredicate(
        (w) => w is Button && w.label.startsWith('Remove '),
      ),
    );
    await settle(tester);
    expect(
      find.text(
        'What it asks changed after this was shown, so nothing was decided. '
        'Look at the card again.',
      ),
      findsOneWidget,
    );
    expect(pages.looked, greaterThan(looked));
    expect(find.textContaining('Lab'), findsWidgets);
    expect(find.text('For support: 0123 4567 89AB CDEF'), findsOneWidget);
  });

  testWidgets('answered on another device: read only', (tester) async {
    await show(
      tester,
      _FakePages([_json(state: 'declined', answeredBy: "Matt's iPhone")]),
    );
    expect(
      find.text("Not allowed on Matt's iPhone. Nothing changed."),
      findsOneWidget,
    );
    expect(_button("Don't allow"), findsNothing);
    expect(
      find.byWidgetPredicate(
        (w) => w is Button && w.label.startsWith('Remove '),
      ),
      findsNothing,
    );
  });

  testWidgets('expired: the card, its row and focus mode all say so, never '
      'that another device answered, and keep what it asked', (tester) async {
    final pages = _FakePages([
      _json(action: 'delete_account', name: '', expiresIn: 0),
    ]);
    final ringing = _workspace(
      waiting: [AccountPageApproval(id: 'web-1', action: 'delete_account')],
    );
    final harness = Harness(ringing)..backend.allowedWord = 'word.sig';
    approver.harness = harness;
    final session = FocusSession(harness.backend);
    addTearDown(session.dispose);
    await harness.show(
      tester,
      home: SingleChildScrollView(
        child: SizedBox(
          width: 600,
          child: AccountPageCard(
            id: 'web-1',
            approvals: pages,
            interval: const Duration(seconds: 1),
          ),
        ),
      ),
    );
    await settle(tester);
    expect(find.text(pageExpiredWords), findsOneWidget);
    // The bell stops ringing for it.
    await harness.apply(tester, _workspace(waiting: []));
    await settle(tester);
    expect(find.text(pageExpiredWords), findsOneWidget);
    expect(pageRequestLine(harness.backend, 'web-1'), pageExpiredWords);
    expect(
      session.outcomeOf('accountPage:web-1')?.words,
      pageExpiredWords,
      reason: "focus mode's foot and row",
    );
    expect(
      pageRequestHead(harness.backend, 'web-1'),
      'Delete your Claktory account?',
    );
    expect(find.textContaining('another device'), findsNothing);
  });

  testWidgets('allowed to delete the account, which signs this device out '
      'with it: the card still says what it did, never to sign in', (
    tester,
  ) async {
    final pages = _FakePages([_json(action: 'delete_account', name: '')]);
    await show(
      tester,
      pages,
      workspace: _workspace(
        waiting: [AccountPageApproval(id: 'web-1', action: 'delete_account')],
      ),
    );
    await tester.tap(_button('Delete account'));
    await settle(tester);
    pages.signedIn = false;
    pages.changes.value++;
    await settle(tester);
    expect(find.text('Your account is being deleted.'), findsOneWidget);
    expect(find.textContaining('sign in'), findsNothing);
  });

  testWidgets('a web request is never a join, nor a join a web request', (
    tester,
  ) async {
    final service = join.MacAccountService()
      ..vouched = false
      ..authorizations = [
        _json(),
        {
          'id': 'req-1',
          'kind': 'claktory',
          'state': 'waiting',
          'expires_in': 500,
          'seen': {'ip': '203.0.113.9'},
          'says': {'name': 'nixos'},
          'fingerprint': 'aaaa',
          'may_approve': true,
        },
      ];
    final account = await join.vouchedMac(service);
    final pages = await DevicePageApprovals(account).requests();
    final joins = await DeviceJoinApprovals(account).requests();
    expect(pages.map((r) => r.id), ['web-1']);
    expect(joins.map((r) => r.id), ['req-1']);
    final items = needsYouItems(_workspace(joins: ['req-1']));
    expect(
      [
        for (final item in items)
          if (item.kind == NeedsYouKind.accountPage) item.sessionId,
      ],
      ['web-1'],
    );
    expect(
      [
        for (final item in items)
          if (item.kind == NeedsYouKind.join) item.sessionId,
      ],
      ['req-1'],
    );
  });
}
