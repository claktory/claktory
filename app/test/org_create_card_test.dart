// An admin agent's request to create an organization (OrgCreateRequest):
// the card in its conversation, the organization read from the starter
// file, the server and what starts, Approve with the digest shown and the
// other answers (DecideOrgCreate), another starter file chosen, the steps
// after Approve, Join once ready, and each failure in its own words.
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/extensions.dart' show StatusMark;
import 'package:factory_app/org/create_card.dart';
import 'package:factory_app/org/join_view.dart' show OrgJoin;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

Workspace _workspace() => Workspace(
  agents: [
    Agent(
      id: 'rivet',
      name: 'Rivet',
      role: 'Admin',
      color: 'blue',
      modelAvailable: true,
    ),
  ],
  selectedAgentId: 'rivet',
);

OrgCreateServer _box({bool noRuntime = false, String rehomeError = ''}) =>
    OrgCreateServer(
      target: 'box-1',
      sshHost: 'box1.acme.com',
      sshUser: 'leo',
      sshPort: 22,
      sshIdentities: ['/Users/leo/.ssh/id_ed25519'],
      sshAgent: true,
      hostKeyType: 'ssh-ed25519',
      hostKeyFingerprint: 'SHA256:abc123',
      hostKey: ComputerHostKey.COMPUTER_HOST_KEY_NEW,
      noRuntime: noRuntime,
      installCommand: noRuntime
          ? "ssh -t box-1 'sudo apt-get install -y podman'"
          : '',
      rehomeError: rehomeError,
    );

OrgCreateRequest _request({
  OrgCreateState state = OrgCreateState.ORG_CREATE_STATE_PENDING,
  String firstAdmin = 'leo@acme.com',
  bool missing = false,
  bool fromDevice = false,
  List<OrgCreateStep> steps = const [],
  OrgCreateFailure failure = OrgCreateFailure.ORG_CREATE_FAILURE_NONE,
  String error = '',
  OrgCreateServer? server,
  String joinLink = '',
  bool starterDeleted = false,
}) => OrgCreateRequest(
  id: 'o1',
  askerId: 'rivet',
  reason: 'Leo asked to set up Acme on box-1.',
  orgName: missing ? '' : 'Acme',
  linkHost: missing ? '' : 'acme.claktory.com',
  doorHost: missing ? '' : 'door.acme.example',
  relayHosts: missing ? [] : ['r1.acme.claktory.com', 'relay.acme.example'],
  firstAdmin: missing ? '' : firstAdmin,
  admissionDomains: missing ? [] : ['acme.com'],
  starterPath: '~/Downloads/acme-claktory-starter.json',
  starterMachine: "Leo's MacBook",
  starterMissing: missing,
  starterFromDevice: fromDevice,
  starterFileName: missing ? '' : 'acme-claktory-starter.json',
  servers: [server ?? _box()],
  orgServer: 'box-1',
  orgSize: 'standard',
  state: state,
  steps: steps,
  failure: failure,
  error: error,
  joinLink: joinLink,
  starterDeleted: starterDeleted,
  digest: 'd-1',
  decidedMs: state == OrgCreateState.ORG_CREATE_STATE_PENDING
      ? Int64.ZERO
      : Int64(DateTime(2026, 11, 30, 3).millisecondsSinceEpoch),
);

Future<Harness> _card(WidgetTester tester, OrgCreateRequest request) async {
  final harness = Harness(_workspace());
  harness.backend.transcript.load(
    Transcript(
      agentId: 'rivet',
      entries: [Entry(seq: Int64(7), orgCreateRequest: request)],
    ),
  );
  await harness.show(tester, size: const Size(1200, 1600));
  await settle(tester);
  return harness;
}

Future<void> _tap(WidgetTester tester, String text) async {
  await tester.ensureVisible(find.text(text).last);
  await settle(tester);
  await tester.tap(find.text(text).last);
  await settle(tester);
}

Finder _rich(String text) => find.text(text, findRichText: true);

void main() {
  test('its line says what approving does', () {
    expect(orgCreateSummary(_request()), 'Set up Acme on box-1?');
    expect(
      orgCreateSummary(_request(missing: true)),
      'Set up an organization on box-1?',
    );
  });

  testWidgets('pending: the organization from its starter file, the server '
      'with ssh\'s rows and what starts', (tester) async {
    await _card(tester, _request());
    expect(find.text('Set up Acme on box-1?'), findsOneWidget);
    expect(find.text('Acme, from acme-claktory-starter.json'), findsOneWidget);
    expect(_rich("Where: Downloads on Leo's MacBook"), findsOneWidget);
    expect(_rich('Address: acme.claktory.com'), findsOneWidget);
    expect(
      _rich(
        'Also uses: r1.acme.claktory.com, relay.acme.example, '
        'door.acme.example',
      ),
      findsOneWidget,
    );
    expect(_rich('Joins first: leo@acme.com'), findsOneWidget);
    expect(
      _rich('Who can join: anyone with an acme.com Google account'),
      findsOneWidget,
    );
    expect(
      find.text(
        "Approving keeps the starter file with Claktory’s secrets on Leo's "
        'MacBook and deletes it from Downloads there.',
      ),
      findsOneWidget,
    );
    expect(find.text('Choose another file…'), findsOneWidget);
    expect(_rich('Goes to: leo@box1.acme.com, port 22'), findsOneWidget);
    expect(_rich('Host key: ED25519 SHA256:abc123'), findsOneWidget);
    expect(_rich("box-1: Acme's Claktory (Standard)"), findsOneWidget);
    expect(
      find.text("Then Acme's Claktory takes over box-1 from Leo's MacBook."),
      findsOneWidget,
    );
    expect(find.text("Rivet's reason"), findsOneWidget);
    expect(
      find.text('Approving allows exactly this, and nothing more.'),
      findsOneWidget,
    );
  });

  testWidgets('Approve sends the digest shown; Decline none; Return replies '
      'with the words typed', (tester) async {
    final harness = await _card(tester, _request());
    await _tap(tester, 'Approve');
    var decide = harness.last.decideOrgCreate;
    expect(decide.agentId, 'rivet');
    expect(decide.seq.toInt(), 7);
    expect(
      decide.action,
      DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_APPROVE,
    );
    expect(decide.digest, 'd-1');
    expect(decide.firstAdmin, isEmpty);
    await _tap(tester, 'Decline');
    decide = harness.last.decideOrgCreate;
    expect(
      decide.action,
      DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_DECLINE,
    );
    expect(decide.digest, isEmpty);

    await tester.enterText(
      find.descendant(
        of: find.byType(OrgCreateCard),
        matching: find.byType(EditableText),
      ),
      'Use box-2 instead.',
    );
    await settle(tester);
    expect(
      tester.widget<Button>(find.widgetWithText(Button, 'Approve')).onPressed,
      isNull,
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await settle(tester);
    decide = harness.last.decideOrgCreate;
    expect(decide.action, DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_REPLY);
    expect(decide.comment, 'Use box-2 instead.');
  });

  testWidgets('no starter file: Choose the starter file…, Approve off until '
      'one is chosen, whose contents and name go to Claktory', (tester) async {
    final picked = pickStarterFile;
    addTearDown(() => pickStarterFile = picked);
    pickStarterFile = () async => (bytes: [1, 2, 3], name: 'acme.json');
    final harness = await _card(tester, _request(missing: true));
    expect(find.text('Choose the starter file first.'), findsOneWidget);
    expect(
      find.text(
        "No starter file at ~/Downloads/acme-claktory-starter.json on Leo's "
        'MacBook.',
      ),
      findsOneWidget,
    );
    expect(
      tester.widget<Button>(find.widgetWithText(Button, 'Approve')).onPressed,
      isNull,
    );
    await _tap(tester, 'Choose the starter file…');
    final decide = harness.last.decideOrgCreate;
    expect(
      decide.action,
      DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_CHOOSE_STARTER,
    );
    expect(decide.starter, [1, 2, 3]);
    expect(decide.starterName, 'acme.json');
  });

  testWidgets('a file chosen on a device is sent, never deleted', (
    tester,
  ) async {
    await _card(tester, _request(fromDevice: true));
    expect(
      find.text(
        "Approving sends the starter file to Claktory on Leo's "
        'MacBook.',
      ),
      findsOneWidget,
    );
    expect(find.textContaining('Where:', findRichText: true), findsNothing);
  });

  testWidgets('a starter file naming no first admin asks for one, and '
      'Approve sends it', (tester) async {
    final harness = await _card(tester, _request(firstAdmin: ''));
    expect(
      tester.widget<Button>(find.widgetWithText(Button, 'Approve')).onPressed,
      isNull,
    );
    expect(find.text("Enter the first admin's email."), findsOneWidget);
    expect(find.text('Email of the first admin'), findsOneWidget);
    await tester.enterText(
      find
          .descendant(
            of: find.byType(OrgCreateCard),
            matching: find.byType(EditableText),
          )
          .first,
      'leo@acme.com',
    );
    await settle(tester);
    await _tap(tester, 'Approve');
    expect(harness.last.decideOrgCreate.firstAdmin, 'leo@acme.com');
  });

  testWidgets('approved: each step as it goes, and that setup carries on', (
    tester,
  ) async {
    await _card(
      tester,
      _request(
        state: OrgCreateState.ORG_CREATE_STATE_APPROVED,
        steps: [
          OrgCreateStep(
            kind: OrgCreateStepKind.ORG_CREATE_STEP_KIND_CHECK,
            state: OrgCreateStepState.ORG_CREATE_STEP_STATE_DONE,
          ),
          OrgCreateStep(
            kind: OrgCreateStepKind.ORG_CREATE_STEP_KIND_START,
            state: OrgCreateStepState.ORG_CREATE_STEP_STATE_DOING,
          ),
          OrgCreateStep(
            kind: OrgCreateStepKind.ORG_CREATE_STEP_KIND_CONNECT,
            state: OrgCreateStepState.ORG_CREATE_STEP_STATE_WAITING,
          ),
        ],
      ),
    );
    expect(find.text('box-1 is ready'), findsOneWidget);
    expect(find.text("Starting Acme's Claktory on box-1…"), findsOneWidget);
    expect(find.text('Connecting acme.claktory.com'), findsOneWidget);
    expect(
      find.text('You can close this window. Setup carries on.'),
      findsOneWidget,
    );
    // Each step's mark drawn, as the checklist's.
    expect(find.byType(StatusMark), findsNWidgets(3));
    expect(find.text('Approve'), findsNothing);
    expect(find.text('Choose another file…'), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('on an iPad, at any width, setup carries on as you leave '
      'Claktory', (tester) async {
    await _card(
      tester,
      _request(state: OrgCreateState.ORG_CREATE_STATE_APPROVED),
    );
    expect(
      find.text('You can leave Claktory. Setup carries on.'),
      findsOneWidget,
    );
  }, variant: TargetPlatformVariant.only(TargetPlatform.iOS));

  testWidgets('done: Acme is ready, and Join Acme opens Join for its link', (
    tester,
  ) async {
    await _card(
      tester,
      _request(
        state: OrgCreateState.ORG_CREATE_STATE_DONE,
        joinLink: 'https://acme.claktory.com/join',
      ),
    );
    expect(find.text('Acme is ready'), findsOneWidget);
    expect(
      find.text(
        'Join it first, as its admin, with leo@acme.com. Then invite your '
        'people.',
      ),
      findsOneWidget,
    );
    await _tap(tester, 'Join Acme');
    expect(
      tester.widget<OrgJoin>(find.byType(OrgJoin)).link,
      Uri.parse('https://acme.claktory.com/join'),
    );
    await tester.pump(const Duration(seconds: 30));
  });

  testWidgets("a server that couldn't be handed over says why, and stays", (
    tester,
  ) async {
    await _card(
      tester,
      _request(
        state: OrgCreateState.ORG_CREATE_STATE_DONE,
        server: _box(rehomeError: "it doesn't run that Claktory."),
        starterDeleted: true,
      ),
    );
    expect(
      find.text(
        "box-1 stays with Leo's MacBook: it doesn't run that Claktory.",
      ),
      findsOneWidget,
    );
    expect(
      find.text(
        "The starter file is kept with Claktory’s secrets on Leo's MacBook, "
        'and was deleted from Downloads.',
      ),
      findsOneWidget,
    );
  });

  testWidgets('claimed by another key: stops loudly, no Try again', (
    tester,
  ) async {
    await _card(
      tester,
      _request(
        state: OrgCreateState.ORG_CREATE_STATE_FAILED,
        failure: OrgCreateFailure.ORG_CREATE_FAILURE_CLAIMED,
      ),
    );
    expect(
      find.text('acme.claktory.com is already taken by another Claktory'),
      findsOneWidget,
    );
    expect(
      find.text(
        'This setup stopped. Don’t invite anyone yet. If you didn’t set up '
        'Acme before, contact whoever provides Acme’s address.',
      ),
      findsOneWidget,
    );
    expect(find.text('Try again'), findsNothing);
    expect(find.text('Check again'), findsNothing);
  });

  testWidgets('no Podman or Docker: the command to run, Copy, and Check '
      'again runs it from the check', (tester) async {
    final harness = await _card(
      tester,
      _request(
        state: OrgCreateState.ORG_CREATE_STATE_FAILED,
        failure: OrgCreateFailure.ORG_CREATE_FAILURE_NO_RUNTIME,
        server: _box(noRuntime: true),
      ),
    );
    expect(
      find.text(
        "box-1 needs Podman or Docker to run Acme's Claktory. Run this in a "
        "terminal on Leo's MacBook. It installs one on box-1, and may ask for "
        "box-1's administrator password. Then check again.",
      ),
      findsOneWidget,
    );
    expect(
      find.textContaining("sudo apt-get install -y podman", findRichText: true),
      findsWidgets,
    );
    await _tap(tester, 'Check again');
    expect(
      harness.last.decideOrgCreate.action,
      DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_CHECK_AGAIN,
    );
  });

  OrgCreateStep step(OrgCreateStepKind kind, OrgCreateStepState state) =>
      OrgCreateStep(kind: kind, state: state);
  const done = OrgCreateStepState.ORG_CREATE_STEP_STATE_DONE;
  const failed = OrgCreateStepState.ORG_CREATE_STEP_STATE_FAILED;
  const waiting = OrgCreateStepState.ORG_CREATE_STEP_STATE_WAITING;

  testWidgets('failed at the hand-over once its Claktory answered: Try the '
      'hand-over again tries it again', (tester) async {
    final harness = await _card(
      tester,
      _request(
        state: OrgCreateState.ORG_CREATE_STATE_FAILED,
        failure: OrgCreateFailure.ORG_CREATE_FAILURE_OTHER,
        error: "box-1 couldn't be handed over.",
        steps: [
          step(OrgCreateStepKind.ORG_CREATE_STEP_KIND_CHECK, done),
          step(OrgCreateStepKind.ORG_CREATE_STEP_KIND_START, done),
          step(OrgCreateStepKind.ORG_CREATE_STEP_KIND_CONNECT, done),
          step(OrgCreateStepKind.ORG_CREATE_STEP_KIND_HAND_OVER, failed),
        ],
      ),
    );
    expect(find.text("box-1 couldn't be handed over."), findsOneWidget);
    await _tap(tester, 'Try the hand-over again');
    expect(
      harness.last.decideOrgCreate.action,
      DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_CHECK_AGAIN,
    );
  });

  testWidgets('failed before its Claktory answered: no hand-over to try '
      'again', (tester) async {
    await _card(
      tester,
      _request(
        state: OrgCreateState.ORG_CREATE_STATE_FAILED,
        failure: OrgCreateFailure.ORG_CREATE_FAILURE_OTHER,
        error: "Acme's Claktory didn't start.",
        steps: [
          step(OrgCreateStepKind.ORG_CREATE_STEP_KIND_CHECK, done),
          step(OrgCreateStepKind.ORG_CREATE_STEP_KIND_START, failed),
          step(OrgCreateStepKind.ORG_CREATE_STEP_KIND_CONNECT, waiting),
          step(OrgCreateStepKind.ORG_CREATE_STEP_KIND_HAND_OVER, waiting),
        ],
      ),
    );
    expect(find.text("Acme's Claktory didn't start."), findsOneWidget);
    expect(find.text('Try the hand-over again'), findsNothing);
    expect(find.text('Check again'), findsNothing);
  });

  testWidgets("ssh's failure leads with nothing installed, in ssh's words", (
    tester,
  ) async {
    await _card(
      tester,
      _request(
        state: OrgCreateState.ORG_CREATE_STATE_FAILED,
        failure: OrgCreateFailure.ORG_CREATE_FAILURE_SSH,
        error: 'Permission denied (publickey).',
      ),
    );
    expect(
      find.text(
        'Nothing was installed. ssh couldn’t sign in to box-1 with your '
        'keys: Permission denied (publickey).',
      ),
      findsOneWidget,
    );
  });

  testWidgets('expired: get a new one from whoever provides the address', (
    tester,
  ) async {
    await _card(
      tester,
      _request(
        state: OrgCreateState.ORG_CREATE_STATE_FAILED,
        failure: OrgCreateFailure.ORG_CREATE_FAILURE_CLAIM_EXPIRED,
      ),
    );
    expect(find.text('This starter file has expired'), findsOneWidget);
    expect(
      find.text(
        'Get a new one from whoever provides Acme’s address, then ask Rivet '
        'again.',
      ),
      findsOneWidget,
    );
  });
}
