// An agent's request to add a computer or to move an agent onto one
// (ComputerRequest): the card in its conversation, in Needs you and on
// focus mode's stage, fact by fact as approving does it, Claktory's
// warning first, Approve (with the digest shown) and Decline
// (DecideComputerRequest), the command to join a computer added without
// ssh, and each decided state.
import 'package:factory_app/computer_request_card.dart';
import 'package:factory_app/controls.dart' show Button;
import 'package:factory_app/inbox.dart';
import 'package:factory_app/needs_you_focus.dart' show FocusStage;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _warning =
    'June read a web page before asking. Check that build-box is your '
    'computer.';

Workspace _workspace({List<Computer> computers = const []}) => Workspace(
  agents: [
    Agent(id: 'june', name: 'June', color: 'green', modelAvailable: true),
    Agent(id: 'mike', name: 'Mike', modelAvailable: true),
  ],
  selectedAgentId: 'june',
  computers: computers,
  remote: RemoteAccess(machine: 'Studio'),
);

ComputerRequest _add({
  bool overSsh = true,
  String warning = '',
  String proxy = '',
  bool agent = true,
  ComputerHostKey hostKey = ComputerHostKey.COMPUTER_HOST_KEY_NEW,
  ComputerRequestState state =
      ComputerRequestState.COMPUTER_REQUEST_STATE_PENDING,
  String computerId = '',
}) => ComputerRequest(
  id: 'r1',
  kind: ComputerRequestKind.COMPUTER_REQUEST_KIND_ADD,
  askerId: 'june',
  warning: warning,
  reason: 'The builds are too slow here.',
  name: 'build-box',
  overSsh: overSsh,
  sshTarget: overSsh ? 'build-box' : '',
  sshHost: overSsh ? 'build.example.com' : '',
  sshUser: overSsh ? 'matt' : '',
  sshPort: overSsh ? 22 : 0,
  sshProxy: proxy,
  sshIdentities: overSsh
      ? ['/Users/matt/.ssh/id_ed25519', '/Users/matt/.ssh/id_rsa']
      : [],
  sshAgent: overSsh && agent,
  hostKeyType: overSsh ? 'ssh-ed25519' : '',
  hostKeyFingerprint: overSsh ? 'SHA256:abc123' : '',
  hostKey: overSsh ? hostKey : null,
  computerId: computerId,
  state: state,
  digest: 'd-1',
  createdMs: Int64(DateTime(2026, 11, 29, 14).millisecondsSinceEpoch),
  decidedMs: state == ComputerRequestState.COMPUTER_REQUEST_STATE_PENDING
      ? Int64.ZERO
      : Int64(DateTime(2026, 11, 29, 14, 2).millisecondsSinceEpoch),
);

ComputerRequest _place({
  List<String> secrets = const ['AWS', 'PIN'],
  bool contained = false,
  String from = '',
}) => ComputerRequest(
  id: 'r2',
  kind: ComputerRequestKind.COMPUTER_REQUEST_KIND_PLACE,
  askerId: 'june',
  reason: 'I need a Linux box for this.',
  agentId: 'june',
  computerId: 'c1',
  computerName: 'build-box',
  computerHost: 'build.example.com',
  repositories: ['/Users/matt/code/factory', '/Users/matt/code/site'],
  secretNames: secrets,
  uploads: true,
  contained: contained,
  fromComputerName: from,
  state: ComputerRequestState.COMPUTER_REQUEST_STATE_PENDING,
  digest: 'd-2',
);

Future<Harness> _card(
  WidgetTester tester,
  ComputerRequest request, {
  List<Computer> computers = const [],
  Size size = const Size(1200, 900),
}) async {
  final harness = Harness(_workspace(computers: computers));
  harness.backend.transcript.load(
    Transcript(
      agentId: 'june',
      entries: [Entry(seq: Int64(12), computerRequest: request)],
    ),
  );
  await harness.show(tester, size: size);
  await settle(tester);
  return harness;
}

Future<void> _tap(WidgetTester tester, String text) async {
  await tester.ensureVisible(find.text(text).last);
  await settle(tester);
  await tester.tap(find.text(text).last);
  await settle(tester);
}

double _top(WidgetTester tester, String text) =>
    tester.getTopLeft(find.text(text)).dy;

void main() {
  test('its line says what approving does', () {
    final workspace = _workspace();
    expect(
      computerRequestSummary(_add(), workspace),
      'Add build-box as a computer?',
    );
    expect(
      computerRequestSummary(_place(), workspace),
      'Move June to build-box?',
    );
  });

  test('where ssh goes names the jump host or the command, never neither', () {
    expect(
      computerRequestDestination(_add()),
      'matt@build.example.com, port 22',
    );
    expect(
      computerRequestDestination(_add(proxy: 'jump.example.com')),
      'matt@build.example.com, port 22, through jump.example.com',
    );
    expect(
      computerRequestDestination(_add(proxy: 'nc -X 5 -x proxy:1080 %h %p')),
      'matt@build.example.com, port 22, through the command in your ssh '
      'settings: nc -X 5 -x proxy:1080 %h %p',
    );
  });

  test('what ssh signs in with: each key, and the ssh-agent when it has '
      'one', () {
    expect(
      computerRequestSignIn(_add()),
      'id_ed25519, id_rsa, and your ssh-agent',
    );
    expect(computerRequestSignIn(_add(agent: false)), 'id_ed25519, id_rsa');
  });

  test('what goes with a moved agent: one secret reads as one', () {
    expect(computerRequestCarries(_place(), 'June'), [
      'The checkouts of factory and site, with their history',
      'The secrets June uses there: AWS and PIN. Each is sent for one '
          "command at a time and isn't kept there.",
      "June's uploaded files",
    ]);
    expect(
      computerRequestCarries(_place(secrets: ['AWS']), 'June')[1],
      "The secret June uses there: AWS. It's sent for one command at a "
      "time and isn't kept there.",
    );
  });

  testWidgets('adding over ssh: the warning first, then where it goes, '
      'with what keys, the host key, what joining installs, and the '
      "agent's reason", (tester) async {
    await _card(tester, _add(warning: _warning, proxy: 'jump.example.com'));
    expect(find.text('June asks'), findsOneWidget);
    expect(find.text(_warning), findsOneWidget);
    expect(find.text('Claktory joins it over ssh for you.'), findsOneWidget);
    // Under the title, before anything it asks.
    expect(
      _top(tester, 'Add build-box as a computer?'),
      lessThan(_top(tester, _warning)),
    );
    expect(
      _top(tester, _warning),
      lessThan(_top(tester, 'Claktory joins it over ssh for you.')),
    );
    expect(
      find.text('Asked for: build-box', findRichText: true),
      findsOneWidget,
    );
    expect(
      find.text(
        'Goes to: matt@build.example.com, port 22, through jump.example.com',
        findRichText: true,
      ),
      findsOneWidget,
    );
    expect(
      find.text(
        'Signs in with your ssh keys: id_ed25519, id_rsa, and your ssh-agent',
        findRichText: true,
      ),
      findsOneWidget,
    );
    expect(
      find.text('Host key: ED25519 SHA256:abc123', findRichText: true),
      findsOneWidget,
    );
    expect(
      find.text('New: approving trusts this key for build.example.com.'),
      findsOneWidget,
    );
    expect(
      find.text(
        'Joining installs this version of Claktory on build-box as matt '
        '(never as root) and keeps it running in the background there.',
      ),
      findsOneWidget,
    );
    expect(
      find.text(
        'After that, moving an agent there takes a request of its own.',
      ),
      findsOneWidget,
    );
    expect(find.text("June's reason"), findsOneWidget);
    expect(
      _top(tester, 'Add build-box as a computer?'),
      lessThan(_top(tester, "June's reason")),
    );
    expect(
      find.text('Approving allows exactly this, and nothing more.'),
      findsOneWidget,
    );
    expect(find.text('Approve'), findsOneWidget);
    expect(find.text('Decline'), findsOneWidget);
  });

  testWidgets('a host key it knows says so; no warning, no box', (
    tester,
  ) async {
    await _card(tester, _add(hostKey: ComputerHostKey.COMPUTER_HOST_KEY_KNOWN));
    expect(find.text("You've connected to it before."), findsOneWidget);
    expect(find.textContaining('read a web page'), findsNothing);
  });

  testWidgets('Approve sends the digest shown; Decline none', (tester) async {
    final harness = await _card(tester, _add());
    await _tap(tester, 'Approve');
    var decide = harness.last.decideComputerRequest;
    expect(decide.agentId, 'june');
    expect(decide.seq.toInt(), 12);
    expect(decide.approve, isTrue);
    expect(decide.digest, 'd-1');
    await _tap(tester, 'Decline');
    decide = harness.last.decideComputerRequest;
    expect(decide.approve, isFalse);
    expect(decide.digest, isEmpty);
  });

  testWidgets('Decline is filled, never bare words', (tester) async {
    await _card(tester, _add());
    expect(
      tester.widget<Button>(find.widgetWithText(Button, 'Decline')).filled,
      isTrue,
    );
  });

  testWidgets('a typed comment turns Approve off; Return replies', (
    tester,
  ) async {
    final harness = await _card(tester, _add());
    await tester.enterText(
      find.descendant(
        of: find.byType(ComputerRequestCard),
        matching: find.byType(EditableText),
      ),
      'Use the other box.',
    );
    await settle(tester);
    expect(
      tester.widget<Button>(find.widgetWithText(Button, 'Approve')).onPressed,
      isNull,
    );
    await tester.sendKeyEvent(LogicalKeyboardKey.enter);
    await settle(tester);
    final decide = harness.last.decideComputerRequest;
    expect(decide.reply, isTrue);
    expect(decide.approve, isFalse);
    expect(decide.comment, 'Use the other box.');
  });

  testWidgets('approved without ssh: the command to run there opens', (
    tester,
  ) async {
    final harness = await _card(
      tester,
      _add(overSsh: false),
      computers: [
        Computer(
          id: 'c9',
          name: 'build-box',
          state: ComputerState.COMPUTER_STATE_JOINING,
        ),
      ],
    );
    expect(
      find.text('You run a command on build-box yourself.'),
      findsOneWidget,
    );
    expect(find.textContaining('Goes to'), findsNothing);
    expect(
      find.text(
        'Joining installs this version of Claktory on build-box and keeps it '
        'running in the background there.',
      ),
      findsOneWidget,
    );
    harness.backend.computerRequestJoin = ComputerJoin(
      computerId: 'c9',
      command: 'curl -fsSL https://example.com/join | sh',
      expiresMs: Int64(
        DateTime.now().add(const Duration(hours: 1)).millisecondsSinceEpoch,
      ),
    );
    await _tap(tester, 'Approve');
    expect(find.text('Join build-box'), findsOneWidget);
  });

  testWidgets('a request changed since it showed: nothing done, and why', (
    tester,
  ) async {
    final harness = await _card(tester, _add());
    harness.backend.refuse =
        'This changed since you read it. A new request shows it as it is now.';
    await _tap(tester, 'Approve');
    const changed =
        'This changed since you read it, so nothing was done. A new request '
        'shows it as it is now.';
    expect(find.text(changed), findsOneWidget);
    harness.backend.refuse = null;
    harness.backend.transcript.load(
      Transcript(
        agentId: 'june',
        entries: [
          Entry(
            seq: Int64(12),
            computerRequest: _add(
              state: ComputerRequestState.COMPUTER_REQUEST_STATE_REPLACED,
            ),
          ),
        ],
      ),
    );
    await settle(tester);
    expect(find.text(changed), findsOneWidget);
    expect(find.text('Approve'), findsNothing);
  });

  testWidgets('moving an agent: from where to where, what goes and what '
      "stays, and that commands there aren't contained", (tester) async {
    await _card(tester, _place());
    expect(find.text('Move June to build-box?'), findsOneWidget);
    expect(
      find.text(
        'From Studio to build-box, which reports itself as build.example.com',
      ),
      findsOneWidget,
    );
    expect(find.text('What goes with June:'), findsOneWidget);
    expect(
      find.text('•  The checkouts of factory and site, with their history'),
      findsOneWidget,
    );
    expect(find.textContaining('The secrets June uses there'), findsOneWidget);
    expect(find.text("•  June's uploaded files"), findsOneWidget);
    expect(
      find.text(
        "June's conversation, memory, checklist and database stay here.",
      ),
      findsOneWidget,
    );
    expect(
      find.text(
        "Agents' commands on build-box aren't contained, so they can read "
        "Claktory's key there.",
      ),
      findsOneWidget,
    );
  });

  testWidgets('moving from another computer names it; a contained one '
      'warns of nothing', (tester) async {
    await _card(tester, _place(contained: true, from: 'Laptop'));
    expect(
      find.text(
        'From Laptop to build-box, which reports itself as build.example.com',
      ),
      findsOneWidget,
    );
    expect(find.textContaining("aren't contained"), findsNothing);
  });

  testWidgets('decided: approved, with when', (tester) async {
    await _card(
      tester,
      _add(state: ComputerRequestState.COMPUTER_REQUEST_STATE_APPROVED),
    );
    expect(
      find.textContaining('Approved · ', findRichText: true),
      findsOneWidget,
    );
    expect(find.text('Approve'), findsNothing);
  });

  testWidgets('decided: failed, with why', (tester) async {
    await _card(
      tester,
      _add(state: ComputerRequestState.COMPUTER_REQUEST_STATE_FAILED)
        ..error = 'ssh refused the key.',
    );
    expect(
      find.textContaining(
        "Approved, but it couldn't be done: ssh refused the key.",
        findRichText: true,
      ),
      findsOneWidget,
    );
  });

  testWidgets('decided: replaced, and replied', (tester) async {
    await _card(
      tester,
      _add(state: ComputerRequestState.COMPUTER_REQUEST_STATE_REPLACED),
    );
    expect(find.text('Replaced by a newer request'), findsOneWidget);
  });

  testWidgets('decided: replied, with the reply', (tester) async {
    await _card(
      tester,
      _add(state: ComputerRequestState.COMPUTER_REQUEST_STATE_DECLINED)
        ..replied = true
        ..comment = 'Not that one.',
    );
    expect(find.textContaining('Replied', findRichText: true), findsOneWidget);
    expect(find.textContaining('Declined', findRichText: true), findsNothing);
    expect(find.text('Not that one.'), findsOneWidget);
  });

  testWidgets('approved without ssh, the computer not joined yet: a new '
      'command to run there', (tester) async {
    final harness = await _card(
      tester,
      _add(
        overSsh: false,
        state: ComputerRequestState.COMPUTER_REQUEST_STATE_APPROVED,
        computerId: 'c9',
      ),
      computers: [
        Computer(
          id: 'c9',
          name: 'build-box',
          state: ComputerState.COMPUTER_STATE_JOINING,
        ),
      ],
    );
    expect(find.text('Waiting for it to join'), findsOneWidget);
    await _tap(tester, 'Show the command…');
    expect(harness.last.addComputer.computerId, 'c9');
  });

  testWidgets('Needs you lists it with its line and its card', (tester) async {
    final harness = Harness(_workspace());
    final entry = Entry(seq: Int64(12), computerRequest: _place());
    expect(waitingSummary(entry, harness.backend), 'Move June to build-box?');
    final card = waitingCard(entry, agentId: 'june');
    expect(card, isA<ComputerRequestCard>());
    expect((card! as ComputerRequestCard).seq, 12);
    expect(card.key, const ValueKey('r2'));
  });

  testWidgets('on a phone the whole card shows, the warning first', (
    tester,
  ) async {
    await _card(tester, _add(warning: _warning), size: const Size(390, 844));
    await tester.ensureVisible(find.text(_warning));
    await settle(tester);
    expect(
      _top(tester, _warning),
      lessThan(_top(tester, 'Claktory joins it over ssh for you.')),
    );
    await tester.ensureVisible(find.text('Approve'));
    await settle(tester);
    expect(find.text('Approve'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets("on focus mode's stage: Approve in the dock sends it", (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1440, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final harness = Harness(
      _workspace()
        ..agents.first.waitingSeqs.add(Int64(3))
        ..selectedAgentId = 'mike',
    );
    harness.backend.entriesById['june/3'] = Entry(
      seq: Int64(3),
      timestampMs: Int64(DateTime.now().millisecondsSinceEpoch),
      computerRequest: _add(warning: _warning),
    );
    await harness.show(tester);
    await settle(tester);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
    await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
    await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
    await settle(tester);
    // The card publishes its answer after the frame it's built in, and the
    // dock draws it in the next.
    await tester.pump();
    Finder onStage(String text) =>
        find.descendant(of: find.byType(FocusStage), matching: find.text(text));
    expect(onStage(_warning), findsOneWidget);
    expect(onStage('Add build-box as a computer?'), findsWidgets);
    final dock = find.byKey(const ValueKey('focus-dock'));
    await tester.tap(find.descendant(of: dock, matching: find.text('Approve')));
    await settle(tester);
    final decide = harness.last.decideComputerRequest;
    expect(decide.approve, isTrue);
    expect(decide.digest, 'd-1');
    expect(decide.seq.toInt(), 3);
  });
}
