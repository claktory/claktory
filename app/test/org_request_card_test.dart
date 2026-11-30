// The org Claktory's requests in its admin's Needs you: a device waiting,
// one signed in with another Google account, the door's notice and someone
// who joined. Each is answered in place through DecideOrgRequest, a quiet
// button opens the org app's tab it belongs to, and History says how it
// ended.
import 'dart:convert';

import 'package:factory_app/app_views/transport.dart';
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/inbox.dart';
import 'package:factory_app/layout.dart' show leaves;
import 'package:factory_app/needs_you_history.dart'
    show HistoryRow, historyEnded, historyWhere, historyWho;
import 'package:factory_app/org_request_card.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

final _now = Int64(DateTime.now().millisecondsSinceEpoch);

final _device = OrgRequest(
  id: 'device:ana-iphone',
  kind: OrgRequestKind.ORG_REQUEST_KIND_DEVICE,
  email: 'ana@acme.com',
  personName: 'Ana',
  deviceName: "Ana's iPhone",
  platform: 'ios',
  deviceNumber: 3,
  perPerson: 3,
  sinceMs: _now,
);

final _otherAccount = OrgRequest(
  id: 'account:ana-mac',
  kind: OrgRequestKind.ORG_REQUEST_KIND_OTHER_ACCOUNT,
  email: 'ana@gmail.com',
  personName: 'Ana',
  platform: 'macos',
  sinceMs: _now,
);

// Words a service outside Claktory wrote: never read as Markdown or links.
const _noticeText =
    '**Turned away** bo@rival.com: see [the log](https://evil.example).';

final _notice = OrgRequest(
  id: 'notice:0123456789abcdef',
  kind: OrgRequestKind.ORG_REQUEST_KIND_DOOR_NOTICE,
  notice: _noticeText,
  sinceMs: _now,
);

final _joined = OrgRequest(
  id: 'joined:cy',
  kind: OrgRequestKind.ORG_REQUEST_KIND_JOINED,
  email: 'cy@acme.com',
  personName: 'Cy',
);

final _orgApp = AppInfo(
  id: 'org',
  name: 'Organization',
  icon: 'users',
  state: AppState.APP_STATE_RUNNING,
  views: [AppViewSpec(id: 'main', title: 'Acme')],
);

Workspace _workspace(List<OrgRequest> requests, {bool orgApp = true}) =>
    Workspace(
      agents: [
        Agent(
          id: 'rivet',
          name: 'Rivet',
          modelAvailable: true,
          status: AgentStatus.AGENT_STATUS_IDLE,
        ),
      ],
      selectedAgentId: 'rivet',
      settings: Settings(userName: 'Matt'),
      org: OrgHere(orgName: 'Acme', bundles: ['admin']),
      orgRequests: requests,
      apps: [if (orgApp) _orgApp],
      appsAvailable: true,
    );

/// [request]'s card as Needs you shows it, opened.
Future<Harness> _showCard(
  WidgetTester tester,
  OrgRequest request, {
  bool orgApp = true,
}) async {
  final harness = Harness(_workspace([request], orgApp: orgApp));
  await harness.show(
    tester,
    home: ListenableBuilder(
      listenable: harness.backend.workspace,
      builder: (context, _) => OrgRequestCard(
        request: orgRequestOf(
          AppScope.of(context).workspace.workspace,
          request.id,
        ),
      ),
    ),
  );
  await settle(tester);
  return harness;
}

List<DecideOrgRequest> _decisions(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasDecideOrgRequest()) message.decideOrgRequest,
];

/// Takes [id] out of the waiting requests, as the backend does once it's
/// dealt with.
Future<void> _dealtWith(WidgetTester tester, Harness harness, String id) async {
  final next = harness.backend.workspace.workspace.deepCopy()
    ..orgRequests.removeWhere((request) => request.id == id);
  harness.backend.workspace.apply(next);
  await settle(tester);
}

Finder _button(String label) => find.widgetWithText(Button, label);

void main() {
  test('one item per waiting request, named by the organization', () {
    final workspace = _workspace([_device, _otherAccount, _notice, _joined]);
    expect(
      [
        for (final item in needsYouItems(workspace))
          if (item.kind == NeedsYouKind.orgRequest) item.key,
      ],
      [
        'org:device:ana-iphone',
        'org:account:ana-mac',
        'org:notice:0123456789abcdef',
        'org:joined:cy',
      ],
    );
    expect(needsYouCount(_workspace([])), 0);
    expect(orgNameOf(workspace), 'Acme');
    expect(
      orgNameOf(_workspace([])..org = OrgHere()),
      'the organization',
      reason: 'before the organization names itself',
    );
  });

  test('each says what it asks in Claktory\'s words', () {
    final workspace = _workspace([]);
    expect(
      orgRequestTitle(workspace, _device),
      'Ana asks to add an iPhone to Acme',
    );
    expect(
      orgRequestBody(workspace, _device),
      "It would be Ana's third device. Acme allows 3 per person.",
    );
    expect(
      orgRequestTitle(workspace, _otherAccount),
      'A different Google account signed in as ana@gmail.com',
    );
    expect(
      orgRequestBody(workspace, _otherAccount),
      "It isn't the Google account Ana joined with.",
    );
    expect(orgRequestTitle(workspace, _notice), "Someone couldn't join Acme");
    expect(orgRequestTitle(workspace, _joined), 'Cy joined Acme');
    expect(
      orgRequestBody(workspace, _joined),
      'Cy has no Claktory to work in yet.',
    );
    expect(
      orgRequestTitle(
        workspace,
        _device.deepCopy()
          ..personName = ''
          ..platform = 'windows',
      ),
      'ana@acme.com asks to add a PC to Acme',
      reason: 'by their email when the directory has no name',
    );
  });

  testWidgets('a device: Allow answers in place, and the card then says '
      'how it ended', (tester) async {
    final harness = await _showCard(tester, _device);
    expect(find.text('Ana asks to add an iPhone to Acme'), findsOneWidget);
    expect(
      find.text("It would be Ana's third device. Acme allows 3 per person."),
      findsOneWidget,
    );
    expect(_button("Don't allow"), findsOneWidget);

    await tester.tap(_button('Allow'));
    await settle(tester);
    expect(_decisions(harness).single.id, 'device:ana-iphone');
    expect(
      _decisions(harness).single.answer,
      OrgRequestAnswer.ORG_REQUEST_ANSWER_ALLOW,
    );
    await _dealtWith(tester, harness, _device.id);
    expect(find.text('Allowed.'), findsOneWidget);
  });

  testWidgets("a device: Don't allow turns it away", (tester) async {
    final harness = await _showCard(tester, _device);
    await tester.tap(_button("Don't allow"));
    await settle(tester);
    expect(
      _decisions(harness).single.answer,
      OrgRequestAnswer.ORG_REQUEST_ANSWER_DENY,
    );
    await _dealtWith(tester, harness, _device.id);
    expect(find.text('Not allowed.'), findsOneWidget);
  });

  testWidgets('another Google account can only be turned away', (tester) async {
    final harness = await _showCard(tester, _otherAccount);
    expect(_button('Allow'), findsNothing);
    await tester.tap(_button("Don't allow"));
    await settle(tester);
    expect(
      _decisions(harness).single.answer,
      OrgRequestAnswer.ORG_REQUEST_ANSWER_DENY,
    );
  });

  testWidgets("the door's notice is its own words, plain, under the "
      "organization's tag; Dismiss puts it away", (tester) async {
    final harness = await _showCard(tester, _notice);
    expect(find.text('From Acme'), findsOneWidget);
    expect(
      find.textContaining(_noticeText, findRichText: true),
      findsOneWidget,
      reason: 'never read as Markdown or a link',
    );
    await tester.tap(_button('Dismiss'));
    await settle(tester);
    expect(
      _decisions(harness).single.answer,
      OrgRequestAnswer.ORG_REQUEST_ANSWER_DISMISS,
    );
    await _dealtWith(tester, harness, _notice.id);
    expect(find.text('Dismissed.'), findsOneWidget);
  });

  testWidgets('dealt with elsewhere, the card says so', (tester) async {
    final harness = await _showCard(tester, _joined);
    await _dealtWith(tester, harness, _joined.id);
    expect(find.text('It was dealt with elsewhere.'), findsOneWidget);
  });

  testWidgets('a refusal shows in the backend\'s words, and the request '
      'still waits', (tester) async {
    final harness = await _showCard(tester, _device);
    harness.backend.refuse = 'Acme already turned this device away.';
    await tester.tap(_button('Allow'));
    await settle(tester);
    expect(find.text('Acme already turned this device away.'), findsOneWidget);
    expect(_button('Allow'), findsOneWidget);
  });

  testWidgets('the quiet button opens the org app on the tab the request '
      'is about', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = await _showCard(tester, _joined);
    harness.backend.appSurfaces['org'] = AppSurfaceData(
      surfaceId: 'org-1',
      appId: 'org',
      title: 'Acme',
      state: AppViewState.open,
      snapshot: '',
    );
    await tester.tap(_button('Open Claktories'));
    await settle(tester);
    final opened = harness.backend.sent
        .where((message) => message.hasOpenAppView())
        .single
        .openAppView;
    expect(opened.appId, 'org');
    expect(jsonDecode(opened.params), containsPair('tab', 'claktories'));
  });

  testWidgets('where apps open beside the conversation, the org app\'s '
      'pane opens on that tab', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = await _showCard(tester, _device);
    final next = harness.backend.workspace.workspace.deepCopy()
      ..settings.openFillingWindow['app'] = false;
    harness.backend.workspace.apply(next);
    await settle(tester);
    await tester.tap(_button('Open Devices'));
    await settle(tester);
    final layout = harness.backend.sent
        .where((message) => message.hasSetLayout())
        .single
        .setLayout;
    final pane = leaves(layout.root)
        .where((pane) => pane.leaf.appId == 'org')
        .single;
    expect(jsonDecode(pane.leaf.params), {'tab': 'devices'});
  });

  testWidgets("without the org app there's no tab to open", (tester) async {
    await _showCard(tester, _device, orgApp: false);
    expect(_button('Open Devices'), findsNothing);
    expect(_button('Allow'), findsOneWidget);
  });

  testWidgets("in Needs you, its row names the organization and what it "
      'asks, and opens on its card', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace([_device]));
    await harness.show(tester);
    await settle(tester);
    harness.page.value = AppPage.inbox;
    await settle(tester);
    final inbox = find.byType(InboxView);
    expect(
      find.descendant(
        of: inbox,
        matching: find.textContaining('Acme', findRichText: true),
      ),
      findsWidgets,
    );
    await tester.tap(
      find
          .descendant(
            of: inbox,
            matching: find.textContaining(
              'Ana asks to add an iPhone',
              findRichText: true,
            ),
          )
          .first,
    );
    await settle(tester);
    expect(find.byType(OrgRequestCard), findsOneWidget);
  });

  group('History', () {
    NeedsYouRecord record(OrgRequest request, NeedsYouOutcome outcome) =>
        NeedsYouRecord(
          kind: NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_ORG_REQUEST,
          orgRequest: request,
          outcome: outcome,
          decidedMs: _now,
        );

    test('says how each ended, as the card did, by the organization', () {
      final workspace = _workspace([]);
      final allowed = record(
        _device,
        NeedsYouOutcome.NEEDS_YOU_OUTCOME_APPROVED,
      );
      expect(historyWho(workspace, allowed), 'Acme');
      expect(historyEnded(workspace, allowed), 'Allowed');
      expect(historyWhere(allowed), 'Open Devices');
      expect(
        historyEnded(
          workspace,
          record(_otherAccount, NeedsYouOutcome.NEEDS_YOU_OUTCOME_DENIED),
        ),
        'Not allowed',
      );
      final dismissed = record(
        _notice,
        NeedsYouOutcome.NEEDS_YOU_OUTCOME_DISMISSED,
      );
      expect(historyEnded(workspace, dismissed), 'Dismissed');
      expect(historyWhere(dismissed), 'Open People');
    });

    testWidgets('its row shows what it asked', (tester) async {
      await Harness(_workspace([])).show(
        tester,
        home: HistoryRow(
          record: record(_device, NeedsYouOutcome.NEEDS_YOU_OUTCOME_APPROVED),
        ),
      );
      await settle(tester);
      expect(find.text('Ana asks to add an iPhone to Acme'), findsOneWidget);
      expect(find.text('Allowed'), findsOneWidget);
    });
  });
}
