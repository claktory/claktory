// An admin agent's request to update Claktory (UpdateRequest): the card in
// its conversation and Needs you, what updates and what it does to the
// agents at work, the agent's reason, Approve doing what Update does on
// this device (DecideUpdateRequest where InstallUpdate went, with the
// same app path), Decline and Reply, each decided state, and the last
// update's line naming who asked.
import 'package:factory_app/inbox.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/update.dart' show updateCloseNotice;
import 'package:factory_app/update_check.dart' show lastUpdateText;
import 'package:factory_app/update_request_card.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace() => Workspace(
  agents: [
    Agent(id: 'rivet', name: 'Rivet', color: 'blue', modelAvailable: true),
    Agent(
      id: 'june',
      name: 'June',
      modelAvailable: true,
      status: AgentStatus.AGENT_STATUS_WORKING,
    ),
  ],
  selectedAgentId: 'rivet',
  version: '0.1.32',
  latestRelease: '0.1.33',
  latestBackend: '0.1.33',
);

UpdateRequest _request({
  UpdateRequestState state = UpdateRequestState.UPDATE_REQUEST_STATE_PENDING,
  bool appOnly = false,
  String error = '',
  bool replied = false,
  String comment = '',
}) => UpdateRequest(
  id: 'u1',
  askerId: 'rivet',
  reason: 'It fixes the stuck uploads you saw.',
  from: '0.1.32',
  to: '0.1.33',
  backend: appOnly ? '0.1.32' : '0.1.33',
  appOnly: appOnly,
  app: true,
  state: state,
  error: error,
  replied: replied,
  comment: comment,
  digest: 'd-9',
  device: state == UpdateRequestState.UPDATE_REQUEST_STATE_PENDING
      ? ''
      : "Matt's MacBook",
  decidedMs: state == UpdateRequestState.UPDATE_REQUEST_STATE_PENDING
      ? Int64.ZERO
      : Int64(DateTime(2026, 11, 29, 14, 2).millisecondsSinceEpoch),
);

Future<Harness> _card(
  WidgetTester tester,
  UpdateRequest request, {
  String appVersion = '0.1.32',
}) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  final harness = Harness(_workspace())
    ..appVersion = appVersion
    ..bundlePath = '/Applications/Factory.app';
  harness.backend.transcript.load(
    Transcript(
      agentId: 'rivet',
      entries: [Entry(seq: Int64(12), updateRequest: request)],
    ),
  );
  await harness.show(tester, size: const Size(1200, 1000));
  await settle(tester);
  return harness;
}

Future<void> _tap(WidgetTester tester, String text) async {
  await tester.ensureVisible(find.text(text).last);
  await settle(tester);
  await tester.tap(find.text(text).last);
  await settle(tester);
}

Finder _inCard(Finder finder) =>
    find.descendant(of: find.byType(UpdateRequestCard), matching: finder);

void main() {
  testWidgets('what it asks, from which version to which, what restarts '
      "with who carries on, this app too, and the agent's reason", (
    tester,
  ) async {
    await _card(tester, _request());
    expect(_inCard(find.text('Rivet asks')), findsOneWidget);
    expect(_inCard(find.text('Update Claktory to v0.1.33?')), findsOneWidget);
    expect(
      _inCard(find.text('From: v0.1.32', findRichText: true)),
      findsOneWidget,
    );
    expect(
      _inCard(find.text('To: v0.1.33', findRichText: true)),
      findsOneWidget,
    );
    expect(
      _inCard(
        find.text(
          'Claktory on this Mac: Restarts. June is working and carries on '
          'after the update.',
          findRichText: true,
        ),
      ),
      findsOneWidget,
    );
    expect(
      _inCard(
        find.text(
          'This app: Closes and opens again by itself.',
          findRichText: true,
        ),
      ),
      findsOneWidget,
    );
    expect(_inCard(find.text("Rivet's reason")), findsOneWidget);
    expect(
      _inCard(find.text('It fixes the stuck uploads you saw.')),
      findsOneWidget,
    );
  });

  testWidgets('an update of the app alone says Claktory keeps running', (
    tester,
  ) async {
    await _card(tester, _request(appOnly: true));
    expect(
      _inCard(
        find.text(
          "Only the app updates. Claktory doesn't restart, and agents keep "
          'working.',
        ),
      ),
      findsOneWidget,
    );
    expect(_inCard(find.textContaining('Restarts.')), findsNothing);
  });

  testWidgets('an app as new as the release says nothing of this app', (
    tester,
  ) async {
    await _card(tester, _request(), appVersion: '0.1.33');
    expect(_inCard(find.textContaining('This app')), findsNothing);
  });

  testWidgets("Approve sends the request's digest with this Mac's app, as "
      'Update would, then this app closes for its update', (tester) async {
    final harness = await _card(tester, _request());
    await _tap(tester, 'Approve');
    final decide = harness.last.decideUpdateRequest;
    expect(
      (
        decide.agentId,
        decide.seq.toInt(),
        decide.approve,
        decide.digest,
        decide.appPath,
      ),
      ('rivet', 12, true, 'd-9', '/Applications/Factory.app'),
    );
    expect(harness.backend.sent.where((m) => m.hasInstallUpdate()), isEmpty);
    await tester.pump(updateCloseNotice);
    expect(harness.quits, 1);
  });

  testWidgets('with this app as new as the release, Approve sends no app', (
    tester,
  ) async {
    final harness = await _card(tester, _request(), appVersion: '0.1.33');
    await _tap(tester, 'Approve');
    expect(harness.last.decideUpdateRequest.appPath, isEmpty);
    expect(harness.quits, 0);
  });

  testWidgets('refused because it changed: says why, and can be approved '
      'again', (tester) async {
    final harness = await _card(tester, _request(), appVersion: '0.1.33');
    harness.backend.refuse =
        'This changed since you read it. Look at it again.';
    await _tap(tester, 'Approve');
    expect(
      _inCard(find.text('This changed since you read it. Look at it again.')),
      findsOneWidget,
    );
    harness.backend.refuse = null;
    await _tap(tester, 'Approve');
    expect(harness.last.decideUpdateRequest.approve, isTrue);
  });

  testWidgets('Decline sends no digest; typed words turn Approve off and '
      'go as a reply', (tester) async {
    final harness = await _card(tester, _request());
    await _tap(tester, 'Decline');
    var decide = harness.last.decideUpdateRequest;
    expect((decide.approve, decide.digest, decide.reply), (false, '', false));
    await tester.enterText(
      _inCard(find.byType(EditableText)).first,
      'Wait until tonight',
    );
    await settle(tester);
    expect(
      _inCard(find.text("Approve can't take words here. Reply sends them.")),
      findsOneWidget,
    );
    await _tap(tester, 'Reply');
    decide = harness.last.decideUpdateRequest;
    expect(
      (decide.approve, decide.reply, decide.comment),
      (false, true, 'Wait until tonight'),
    );
  });

  testWidgets('decided: approved on which device, updated, failed with why, '
      'declined, replied and replaced', (tester) async {
    for (final (request, said) in [
      (
        _request(state: UpdateRequestState.UPDATE_REQUEST_STATE_APPROVED),
        'Approved · updating',
      ),
      (
        _request(state: UpdateRequestState.UPDATE_REQUEST_STATE_INSTALLED),
        'Updated to v0.1.33',
      ),
      (
        _request(
          state: UpdateRequestState.UPDATE_REQUEST_STATE_FAILED,
          error:
              "Claktory tried v0.1.33 but it didn't start, so it went back to "
              'v0.1.32.',
        ),
        "Approved, but it couldn't be done: Claktory tried v0.1.33 but it "
            "didn't start, so it went back to v0.1.32.",
      ),
      (
        _request(state: UpdateRequestState.UPDATE_REQUEST_STATE_DECLINED),
        'Declined',
      ),
      (
        _request(
          state: UpdateRequestState.UPDATE_REQUEST_STATE_DECLINED,
          replied: true,
        ),
        'Replied',
      ),
      (
        _request(state: UpdateRequestState.UPDATE_REQUEST_STATE_REPLACED),
        'Replaced by a newer request',
      ),
    ]) {
      expect(updateRequestOutcome(request), said);
    }
    await _card(
      tester,
      _request(state: UpdateRequestState.UPDATE_REQUEST_STATE_INSTALLED),
    );
    expect(
      _inCard(find.textContaining("on Matt's MacBook", findRichText: true)),
      findsOneWidget,
    );
    expect(_inCard(find.text('Approve')), findsNothing);
  });

  testWidgets('Needs you lists it with its line and its card', (tester) async {
    final harness = Harness(_workspace());
    final entry = Entry(seq: Int64(12), updateRequest: _request());
    expect(
      waitingSummary(entry, harness.backend),
      'Update Claktory to v0.1.33?',
    );
    final card = waitingCard(entry, agentId: 'rivet');
    expect(card, isA<UpdateRequestCard>());
    expect((card! as UpdateRequestCard).seq, 12);
  });

  test('the last update names the agent that asked and the device that '
      'approved it', () {
    final now = DateTime(2026, 11, 29, 16);
    final workspace = _workspace()
      ..lastUpdate = UpdateRecord(
        from: '0.1.32',
        to: '0.1.33',
        by: "Matt's MacBook",
        askerId: 'rivet',
        startedMs: Int64(DateTime(2026, 11, 29, 14).millisecondsSinceEpoch),
        doneMs: Int64(DateTime(2026, 11, 29, 14, 1).millisecondsSinceEpoch),
      );
    expect(
      lastUpdateText(workspace, now),
      "Updated to v0.1.33, asked by Rivet and approved on Matt's MacBook, "
      '1 h ago.',
    );
  });
}
