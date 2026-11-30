import 'dart:async';

import 'package:factory_app/computers.dart';
import 'package:factory_app/controls.dart'
    show Button, Select, Toggle, showModal;
import 'package:factory_app/forms.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scope.dart' show AppPage;
import 'package:factory_app/sidebar.dart' show Sidebar;
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/rendering.dart' show RenderParagraph;
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';
import 'phone_test.dart' show menuButton, showPhone;
import 'rivet_test.dart' show admin, selecting;

final _now = DateTime.now().millisecondsSinceEpoch;

Computer _buildBox({
  ComputerState state = ComputerState.COMPUTER_STATE_CONNECTED,
}) => Computer(
  id: 'c1',
  name: 'build-box',
  os: 'Linux',
  hostName: 'build-box.lan',
  state: state,
  diskFreeBytes: Int64(12000000000),
  lastSeenMs: Int64(_now - 3 * 3600000),
);

Workspace _workspace({List<Computer>? computers}) => Workspace(
  projects: [Project(id: 'p1', name: 'Factory', path: '/Users/me/factory')],
  agents: [
    Agent(id: 'home', projectId: 'p1', name: 'June', modelAvailable: true),
    Agent(
      id: 'away',
      projectId: 'p1',
      name: 'Kai',
      computerId: 'c1',
      modelAvailable: true,
    ),
  ],
  computers: computers ?? [_buildBox()],
  remote: RemoteAccess(machine: 'mac-mini'),
  vault: VaultState(
    exists: true,
    unlocked: true,
    secrets: [
      SecretInfo(
        id: 's1',
        name: 'AWS',
        grants: [SecretGrant(agentId: 'away')],
      ),
      SecretInfo(
        id: 's2',
        name: 'PIN',
        grants: [SecretGrant(agentId: 'home')],
      ),
    ],
  ),
  focusedProjectId: 'p1',
  selectedAgentId: 'home',
);

Future<Harness> _settings(WidgetTester tester, Workspace workspace) async {
  final harness = Harness(workspace);
  await harness.show(tester, size: const Size(1200, 900));
  await settle(tester);
  harness.page.value = AppPage.settings;
  await settle(tester);
  harness.backend.settingsSection.value = 'computers';
  await settle(tester);
  return harness;
}

Iterable<AddComputer> _adds(Harness harness) => [
  for (final message in harness.backend.sent)
    if (message.hasAddComputer()) message.addComputer,
];

void main() {
  test("a computer's state in words, plainly when it can't run agents", () {
    expect(computerStateText(_buildBox()), 'Connected');
    expect(
      computerStateText(
        _buildBox(state: ComputerState.COMPUTER_STATE_OFFLINE)
          ..lastSeenMs = Int64(
            DateTime(2026, 11, 29, 14, 2).millisecondsSinceEpoch,
          ),
      ),
      'Offline since 14:02',
    );
    expect(
      computerBoxState(
        _buildBox()..problem = ComputerProblem.COMPUTER_PROBLEM_NO_CONTAINMENT,
      ),
      "Can't take agents",
    );
    expect(
      computerBoxState(_buildBox(state: ComputerState.COMPUTER_STATE_OFFLINE)),
      'Offline',
    );
  });

  test("a computer's update in words: under way, offline as it restarts, "
      'and one that needs a line run there', () {
    final updating = _buildBox()..updatingTo = 'v0.1.32';
    expect(computerStateText(updating), 'Updating to v0.1.32…');
    expect(computerBoxState(updating), 'Updating');
    final restarting = _buildBox(state: ComputerState.COMPUTER_STATE_OFFLINE)
      ..problem = ComputerProblem.COMPUTER_PROBLEM_OLDER_VERSION
      ..updatingTo = 'v0.1.32';
    expect(computerStateText(restarting), 'Updating to v0.1.32…');
    // The sidebar's box says the same, and none of it in red: it isn't
    // trouble.
    expect(computerBoxSays(restarting), ComputerBox.updating);
    expect(
      computerBoxSays(
        _buildBox(state: ComputerState.COMPUTER_STATE_OFFLINE)
          ..problem = ComputerProblem.COMPUTER_PROBLEM_OLDER_VERSION,
      ),
      ComputerBox.updating,
    );
    final needsLine = _buildBox()..updateCommand = 'curl … | sh';
    expect(computerStateText(needsLine), 'Needs one line run there to update');
    expect(computerBoxState(needsLine), 'Needs updating');
    // Offline and older, needing its line: it isn't updating itself.
    expect(
      computerStateText(
        _buildBox(state: ComputerState.COMPUTER_STATE_OFFLINE)
          ..problem = ComputerProblem.COMPUTER_PROBLEM_OLDER_VERSION
          ..updateCommand = 'curl … | sh'
          ..lastSeenMs = Int64(
            DateTime(2026, 11, 29, 14, 2).millisecondsSinceEpoch,
          ),
      ),
      'Offline since 14:02',
    );
    expect(
      computerBoxSays(
        _buildBox(state: ComputerState.COMPUTER_STATE_OFFLINE)
          ..problem = ComputerProblem.COMPUTER_PROBLEM_OLDER_VERSION
          ..updateCommand = 'curl … | sh',
      ),
      ComputerBox.offline,
    );
  });

  testWidgets('Settings → Computers: a computer that needs a line run shows '
      "it with Copy, and a failed update says why", (tester) async {
    await _settings(
      tester,
      _workspace(
        computers: [
          _buildBox()
            ..updateCommand = 'curl -fsSL https://example.com/u | sh'
            ..updateFailed = 'The download was refused.',
        ],
      ),
    );
    expect(
      find.textContaining('Needs one line run there to update'),
      findsOneWidget,
    );
    expect(
      find.text(
        'To update build-box, run this line in a terminal there, as the user '
        'its agents work as. Its agents keep working meanwhile.',
      ),
      findsOneWidget,
    );
    expect(
      find.textContaining(
        'curl -fsSL https://example.com/u',
        findRichText: true,
      ),
      findsOneWidget,
    );
    expect(
      find.text(
        "Couldn't update: The download was refused. build-box keeps working "
        'on the version it has.',
      ),
      findsOneWidget,
    );
  });

  testWidgets('Settings → Computers: while it updates, neither the line nor '
      'the last failure', (tester) async {
    await _settings(
      tester,
      _workspace(
        computers: [
          _buildBox()
            ..updatingTo = 'v0.1.32'
            ..updateCommand = 'curl -fsSL https://example.com/u | sh'
            ..updateFailed = 'The download was refused.',
        ],
      ),
    );
    expect(find.textContaining('Updating to v0.1.32…'), findsOneWidget);
    expect(
      find.textContaining(
        'curl -fsSL https://example.com/u',
        findRichText: true,
      ),
      findsNothing,
    );
    expect(find.textContaining("Couldn't update"), findsNothing);
  });

  test("a failed update's reason ends its sentence", () {
    expect(
      updateFailedText(_buildBox()..updateFailed = 'the release was refused'),
      "Couldn't update: the release was refused. build-box keeps working on "
      'the version it has.',
    );
    expect(
      updateFailedText(
        _buildBox()
          ..updateFailed = 'The release was refused.'
          ..version = 'v0.1.31',
      ),
      "Couldn't update: The release was refused. build-box keeps working on "
      'v0.1.31.',
    );
  });

  test('moving an agent with one secret says it is used there', () {
    final workspace = _workspace();
    expect(
      placingNote(workspace, workspace.agents.first, _buildBox()),
      'Its commands run on build-box from then on. Its conversation stays '
      'here. Files June makes stay on build-box. June can still reach your '
      "project's folders here by name. Its secret PIN is used on build-box "
      'too.',
    );
  });

  test('an agent whose folder is no git repository, or that has no checkout '
      "of its own, is told the files it makes there stay there; its checkout "
      'goes along only from a git repository', () {
    final workspace = _workspace();
    final agent = workspace.agents.first..name = 'Otto';
    const stays =
        'Files Otto makes stay on build-box. Otto can still reach your '
        "project's folders here by name.";
    const goes = "Its checkout goes there too, with the repository's history.";

    expect(placingNote(workspace, agent, _buildBox()), contains(stays));
    agent.extensions.add(AgentExtension(id: 'tree', enabled: true));
    expect(placingNote(workspace, agent, _buildBox()), contains(stays));
    expect(
      placingNote(workspace, agent, _buildBox()),
      isNot(contains(goes)),
      reason: 'no git repository to check out',
    );

    agent.folderGit = true;
    expect(placingNote(workspace, agent, _buildBox()), contains(goes));
    expect(placingNote(workspace, agent, _buildBox()), isNot(contains(stays)));

    agent.extensions.clear();
    expect(
      placingNote(workspace, agent, _buildBox()),
      contains(stays),
      reason: 'a git folder, but no checkout of its own',
    );
    // Coming home, nothing stays behind.
    expect(placingNote(workspace, agent, null), isNot(contains(stays)));
  });

  testWidgets('Settings → Computers: each computer, its state and what it '
      'runs, and Remove says its agents come back and its files stay', (
    tester,
  ) async {
    final harness = await _settings(tester, _workspace());
    expect(find.text('build-box'), findsWidgets);
    expect(
      find.text('Connected · build-box.lan · Linux · 12.0 GB free · 1 agent'),
      findsOneWidget,
    );
    expect(find.text('Show the command…'), findsNothing);
    await tester.tap(find.text('Remove…'));
    await settle(tester);
    expect(find.text('Remove build-box?'), findsOneWidget);
    expect(
      find.text(
        'Its agent comes back to mac-mini first and carries on there. Files '
        "on build-box stay there: Claktory doesn't delete them. To use "
        'build-box again, add it again.',
      ),
      findsOneWidget,
    );
    await tester.tap(find.text('Remove').last);
    await settle(tester);
    expect(
      harness.backend.sent
          .where((m) => m.hasRemoveComputer())
          .single
          .removeComputer
          .computerId,
      'c1',
    );
  });

  testWidgets('Add a computer: its name, then the command to run there, '
      'kept only while it shows, until it joins', (tester) async {
    final harness = await _settings(tester, _workspace(computers: []));
    expect(find.text('No computers yet.'), findsOneWidget);
    harness.backend
      ..computerJoin = ComputerJoin(
        computerId: 'c1',
        command:
            'curl -fsSL https://claktory.com/install.sh | sh -s -- '
            '--worker <<<JOIN',
        expiresMs: Int64(_now + 600000),
      )
      ..onSend = (message) {
        if (!message.hasAddComputer()) return;
        harness.backend.workspace.apply(
          harness.backend.workspace.workspace.deepCopy()
            ..computers.add(
              Computer(
                id: 'c1',
                name: message.addComputer.name,
                state: ComputerState.COMPUTER_STATE_JOINING,
                joinExpiresMs: Int64(_now + 600000),
              ),
            ),
        );
      };
    await tester.tap(find.text('Add a computer…'));
    await settle(tester);
    await tester.enterText(find.byType(EditableText).last, 'build-box');
    await tester.pump();
    await tester.tap(find.text('Add'));
    await settle(tester);
    expect(_adds(harness).single.name, 'build-box');
    expect(_adds(harness).single.ssh, isEmpty);
    expect(find.text('Join build-box'), findsOneWidget);
    expect(find.textContaining('--worker', findRichText: true), findsWidgets);
    expect(find.textContaining('It works once, until'), findsOneWidget);
    expect(find.text('Waiting for it to join'), findsOneWidget);

    harness.backend.workspace.apply(
      harness.backend.workspace.workspace.deepCopy()
        ..computers.first.state = ComputerState.COMPUTER_STATE_CONNECTED
        ..computers.first.joinExpiresMs = Int64.ZERO,
    );
    await settle(tester);
    expect(find.text('build-box joined'), findsOneWidget);
    expect(find.textContaining('--worker', findRichText: true), findsNothing);
  });

  group('a computer that runs Claktories, not agents', () {
    Future<void> add(
      WidgetTester tester,
      String name, {
      bool host = true,
    }) async {
      await tester.tap(find.text('Add a computer…'));
      await settle(tester);
      if (host) {
        await tester.tap(find.text('Runs Claktories, not agents'));
        await settle(tester);
      }
      await tester.enterText(
        find
            .descendant(
              of: find.byType(AddComputerForm),
              matching: find.byType(EditableText),
            )
            .first,
        name,
      );
      await tester.pump();
      await tester.tap(find.text('Add'));
      await settle(tester);
    }

    testWidgets("on one's own Claktory: it says what a host is, adds one "
        'as a host, and says what to run there and when it joined', (
      tester,
    ) async {
      final harness = await _settings(tester, _workspace(computers: []));
      harness.backend
        ..computerJoin = ComputerJoin(
          computerId: 'h1',
          command: 'install --join <<<HOST',
          expiresMs: Int64(_now + 600000),
        )
        ..onSend = (message) {
          if (!message.hasAddComputer()) return;
          harness.backend.workspace.apply(
            harness.backend.workspace.workspace.deepCopy()
              ..computers.add(
                Computer(
                  id: 'h1',
                  name: message.addComputer.name,
                  state: ComputerState.COMPUTER_STATE_JOINING,
                  role: message.addComputer.role,
                ),
              ),
          );
        };
      await tester.tap(find.text('Add a computer…'));
      await settle(tester);
      expect(
        find.textContaining('runs whole Claktories in containers'),
        findsOneWidget,
      );
      await tester.tap(find.byType(Toggle).first);
      await settle(tester);
      expect(find.textContaining('with Podman or Docker'), findsOneWidget);
      await tester.tap(find.text('Cancel'));
      await settle(tester);
      await add(tester, 'rack-one');
      expect(
        (_adds(harness).single.name, _adds(harness).single.role),
        ('rack-one', ComputerRole.COMPUTER_ROLE_HOST),
      );
      expect(find.text('Join rack-one'), findsOneWidget);
      expect(
        find.textContaining('the user its Claktories should run as'),
        findsOneWidget,
      );
      expect(find.textContaining('<<<HOST', findRichText: true), findsWidgets);
      harness.backend.workspace.apply(
        harness.backend.workspace.workspace.deepCopy()
          ..computers.first.state = ComputerState.COMPUTER_STATE_CONNECTED,
      );
      await settle(tester);
      expect(find.text('rack-one joined'), findsOneWidget);
      expect(find.text('rack-one can run Claktories now.'), findsOneWidget);
    });

    testWidgets('left off, it adds a worker as before', (tester) async {
      final harness = await _settings(tester, _workspace(computers: []));
      await add(tester, 'build-box', host: false);
      expect(_adds(harness).single.hasRole(), isFalse);
    });

    for (final org in [
      OrgHere(orgName: 'Serac', bundles: ['owner'], role: 'member'),
      OrgHere(orgName: 'Serac', bundles: ['admin'], role: 'org'),
    ]) {
      testWidgets("in an organization, not for ${org.bundles.single} "
          "without deploying (an admin's bundle alone isn't enough)", (
        tester,
      ) async {
        await _settings(tester, _workspace(computers: [])..org = org);
        await tester.tap(find.text('Add a computer…'));
        await settle(tester);
        expect(find.text('Add a computer'), findsOneWidget);
        expect(find.text('Runs Claktories, not agents'), findsNothing);
      });
    }

    testWidgets("in an organization, for whoever may deploy; to one who "
        "can't see the host yet, what to run there all the same", (
      tester,
    ) async {
      final deployer = _workspace(computers: [])
        ..org = OrgHere(
          orgName: 'Serac',
          bundles: ['admin'],
          role: 'org',
          mayDeploy: true,
        );
      final harness = await _settings(tester, deployer);
      harness.backend.computerJoin = ComputerJoin(
        computerId: 'h2',
        command: 'install --join <<<HOST',
        expiresMs: Int64(_now + 600000),
      );
      await add(tester, 'rack-two');
      expect(_adds(harness).single.role, ComputerRole.COMPUTER_ROLE_HOST);
      expect(find.text('This computer was removed.'), findsNothing);
      expect(find.text('Join rack-two'), findsOneWidget);
      expect(find.textContaining('<<<HOST', findRichText: true), findsWidgets);
    });
  });

  for (final (who, org, manages) in [
    (
      'custody without deploying',
      OrgHere(orgName: 'Serac', role: 'org'),
      false,
    ),
    (
      'one who may deploy',
      OrgHere(orgName: 'Serac', role: 'org', mayDeploy: true),
      true,
    ),
    ("one's own Claktory", null, true),
  ]) {
    testWidgets("a host's row to $who: Remove and its command only for "
        'whoever may deploy', (tester) async {
      final workspace = _workspace(
        computers: [
          Computer(
            id: 'h1',
            name: 'rack-one',
            role: ComputerRole.COMPUTER_ROLE_HOST,
            state: ComputerState.COMPUTER_STATE_JOINING,
            joinExpiresMs: Int64(_now + 600000),
          ),
        ],
      );
      if (org != null) workspace.org = org;
      await _settings(tester, workspace);
      // The section shows this one row: its buttons are the only ones.
      final shown = manages ? findsOneWidget : findsNothing;
      expect(find.text('Remove…'), shown);
      expect(find.text('Show the command…'), shown);
    });
  }

  testWidgets('Add a computer over ssh: Add starts joining it over ssh, '
      'and the dialog says how it goes', (tester) async {
    final harness = await _settings(tester, _workspace(computers: []));
    harness.backend.onSend = (message) {
      if (!message.hasAddComputer()) return;
      harness.backend.workspace.apply(
        harness.backend.workspace.workspace.deepCopy()
          ..computers.add(
            Computer(
              id: 'c1',
              name: 'build-box',
              state: ComputerState.COMPUTER_STATE_JOINING,
              ssh: 'matt@build-box',
            ),
          ),
      );
    };
    harness.backend.computerJoin = ComputerJoin(
      computerId: 'c1',
      command: 'install --worker',
    );
    await tester.tap(find.text('Add a computer…'));
    await settle(tester);
    // The switch first, before any name; its words turn it over too.
    await tester.tap(
      find.byWidgetPredicate(
        (w) => w is Toggle && w.label == 'Run it over ssh for me',
      ),
    );
    await settle(tester);
    expect(find.text('ssh to'), findsOneWidget);
    await tester.tap(find.text('Run it over ssh for me'));
    await settle(tester);
    expect(find.text('ssh to'), findsNothing);
    await tester.tap(find.text('Run it over ssh for me'));
    await settle(tester);
    expect(find.text('ssh to'), findsOneWidget);
    await tester.enterText(
      find
          .descendant(
            of: find.byType(AddComputerForm),
            matching: find.byType(EditableText),
          )
          .first,
      'build-box',
    );
    await settle(tester);
    // Not yet: where to ssh to is missing.
    await tester.tap(find.text('Add'));
    await settle(tester);
    expect(_adds(harness), isEmpty);
    await tester.enterText(find.byType(EditableText).last, 'matt@build-box');
    await tester.pump();
    await tester.tap(find.text('Add'));
    await settle(tester);
    expect(
      (_adds(harness).single.name, _adds(harness).single.ssh),
      ('build-box', 'matt@build-box'),
    );
    await settle(tester);
    expect(
      harness.backend.sent
          .where((m) => m.hasJoinComputerOverSsh())
          .single
          .joinComputerOverSsh
          .computerId,
      'c1',
    );
    void computer(void Function(Computer) change) {
      final next = harness.backend.workspace.workspace.deepCopy();
      change(next.computers.single);
      harness.backend.workspace.apply(next);
    }

    Finder inDialog(String text) => find.descendant(
      of: find.byType(AddComputerForm),
      matching: find.text(text),
    );
    Finder inDialogContaining(String text) => find.descendant(
      of: find.byType(AddComputerForm),
      matching: find.textContaining(text),
    );
    computer((c) => c.sshJoining = true);
    await settle(tester);
    expect(inDialog('Joining over ssh…'), findsOneWidget);
    expect(
      tester
          .widget<Button>(
            find.descendant(
              of: find.byType(AddComputerForm),
              matching: find.widgetWithText(Button, 'Join over ssh'),
            ),
          )
          .onPressed,
      isNull,
    );
    // Failed: why, in full, and it can be tried again.
    computer(
      (c) => c
        ..sshJoining = false
        ..sshError =
            "ssh couldn't sign in to matt@build-box with your keys.\n\n"
            'Permission denied (publickey).',
    );
    await settle(tester);
    expect(inDialog('Joining over ssh…'), findsNothing);
    expect(
      inDialog("ssh couldn't sign in to matt@build-box with your keys."),
      findsOneWidget,
    );
    expect(inDialog('Permission denied (publickey).'), findsOneWidget);
    await tester.tap(inDialog('Join over ssh'));
    await settle(tester);
    expect(
      harness.backend.sent.where((m) => m.hasJoinComputerOverSsh()),
      hasLength(2),
    );
    // Refused: the backend's words.
    harness.backend.refuse = 'build-box has joined already.';
    await tester.tap(inDialog('Join over ssh'));
    await settle(tester);
    expect(inDialogContaining('build-box has joined already.'), findsOneWidget);
    harness.backend.refuse = null;
    computer(
      (c) => c
        ..sshError = ''
        ..state = ComputerState.COMPUTER_STATE_CONNECTED,
    );
    await settle(tester);
    expect(find.text('build-box joined'), findsOneWidget);
    expect(find.text('Join over ssh'), findsNothing);
  });

  testWidgets('Settings → Computers: one added with ssh joins over ssh from '
      'its row; one connected shows its gauges', (tester) async {
    final joining = _buildBox(state: ComputerState.COMPUTER_STATE_JOINING)
      ..ssh = 'matt@build-box'
      ..sshError = 'ssh to matt@build-box ended with exit code 255.';
    final sampled = DateTime(2026, 11, 29, 9, 41).millisecondsSinceEpoch;
    final connected = _buildBox()
      ..id = 'c2'
      ..name = 'gpu-box'
      ..machine = Machine(
        cpuPercent: 37,
        cores: 16,
        memoryTotal: Int64(64000000000),
        memoryUsed: Int64(12000000000),
        volumes: [
          Volume(
            mount: '/',
            total: Int64(1000000000000),
            available: Int64(400000000000),
            uses: ["Agents' folders"],
          ),
        ],
      )
      ..sampledMs = Int64(sampled);
    final harness = await _settings(
      tester,
      _workspace(computers: [joining, connected]),
    );
    expect(
      find.text('ssh to matt@build-box ended with exit code 255.'),
      findsOneWidget,
    );
    // Its state says it failed, not that it waits, over why.
    expect(find.textContaining("Couldn't join over ssh"), findsWidgets);
    expect(find.textContaining('Waiting for it to join'), findsNothing);
    await tester.tap(find.text('Join over ssh'));
    await settle(tester);
    expect(harness.backend.sent.single.joinComputerOverSsh.computerId, 'c1');
    expect(find.text('37% of 16 cores'), findsOneWidget);
    expect(find.text('12.0 GB of 64.0 GB'), findsOneWidget);
    expect(find.text('400 GB free of 1.0 TB'), findsOneWidget);
    expect(find.text("Agents' folders"), findsOneWidget);
    expect(find.text('Updated at 09:41, every minute'), findsOneWidget);
  });

  testWidgets('once its join code runs out, a row offers Show the command… '
      'rather than Join over ssh, which could only be refused', (tester) async {
    final expiring = _buildBox(state: ComputerState.COMPUTER_STATE_JOINING)
      ..ssh = 'matt@build-box'
      ..joinExpiresMs = Int64(DateTime.now().millisecondsSinceEpoch + 400);
    final expired = _buildBox(state: ComputerState.COMPUTER_STATE_JOINING)
      ..id = 'c2'
      ..name = 'gpu-box'
      ..ssh = 'matt@gpu-box'
      ..problem = ComputerProblem.COMPUTER_PROBLEM_JOIN_EXPIRED;
    await _settings(tester, _workspace(computers: [expiring, expired]));
    expect(find.text('Join over ssh'), findsOneWidget);
    expect(find.text('Show the command…'), findsNWidgets(2));
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 500)),
    );
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('Join over ssh'), findsNothing);
    expect(find.text('Show the command…'), findsNWidgets(2));
  });

  testWidgets('a computer waiting to join shows a new command on asking, '
      'never one kept from before', (tester) async {
    final harness = await _settings(
      tester,
      _workspace(
        computers: [_buildBox(state: ComputerState.COMPUTER_STATE_JOINING)],
      ),
    );
    harness.backend.computerJoin = ComputerJoin(
      computerId: 'c1',
      command: 'install --worker',
      expiresMs: Int64(_now + 600000),
    );
    expect(find.textContaining('--worker', findRichText: true), findsNothing);
    await tester.tap(find.text('Show the command…'));
    await settle(tester);
    await settle(tester);
    expect(_adds(harness).single.computerId, 'c1');
    expect(find.text('Getting a command…'), findsNothing);
    expect(find.text('Join build-box'), findsOneWidget);
    expect(find.textContaining('--worker', findRichText: true), findsWidgets);
  });

  testWidgets("the sidebar: another computer's agents in a box that names it "
      'and says whether it is connected; its head opens Settings → '
      'Computers', (tester) async {
    final harness = Harness(
      _workspace(
        computers: [_buildBox(state: ComputerState.COMPUTER_STATE_OFFLINE)],
      ),
    );
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);
    final box = find.byKey(const ValueKey('computer-box/c1'));
    expect(box, findsOneWidget);
    expect(
      find.descendant(of: box, matching: find.text('build-box')),
      findsOneWidget,
    );
    expect(
      find.descendant(of: box, matching: find.text('Offline')),
      findsOneWidget,
    );
    expect(
      find.descendant(of: box, matching: find.text('Kai')),
      findsOneWidget,
    );
    expect(find.descendant(of: box, matching: find.text('June')), findsNothing);
    expect(find.text('June'), findsWidgets);
    await tester.tap(
      find.descendant(of: box, matching: find.text('build-box')),
    );
    await settle(tester);
    expect(harness.backend.settingsSection.value, 'computers');
  });

  testWidgets("on a phone, the drawer boxes another computer's agents too, "
      'and its words fit', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    tester.platformDispatcher.textScaleFactorTestValue = 53 / 17;
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await showPhone(
      tester,
      _workspace(
        computers: [
          _buildBox(state: ComputerState.COMPUTER_STATE_OFFLINE)
            ..name = 'the build box under the stairs',
        ],
      ),
    );
    await tester.tap(menuButton());
    await pumpFrames(tester);
    if (find.text('Kai').evaluate().isEmpty) {
      await tester.tap(find.text('Factory').first);
      await pumpFrames(tester);
    }
    final box = find.byKey(const ValueKey('computer-box/c1'));
    await tester.ensureVisible(box);
    await pumpFrames(tester);
    expect(
      find.descendant(of: box, matching: find.text('Kai')),
      findsOneWidget,
    );
    expect(
      find.descendant(of: box, matching: find.text('Offline')),
      findsOneWidget,
    );
    // The name whole, wrapped, its state under it rather than beside it.
    final name = find.descendant(
      of: box,
      matching: find.text('the build box under the stairs'),
    );
    final paragraph = tester.renderObject<RenderParagraph>(name);
    expect(paragraph.didExceedMaxLines, isFalse);
    expect(paragraph.size.width, greaterThan(100));
    expect(
      tester
          .getTopLeft(find.descendant(of: box, matching: find.text('Offline')))
          .dy,
      greaterThanOrEqualTo(tester.getBottomLeft(name).dy),
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets('no box where no agent works on another computer', (
    tester,
  ) async {
    final workspace = _workspace()..agents.removeWhere((a) => a.id == 'away');
    final harness = Harness(workspace);
    await harness.show(tester, size: const Size(1200, 900));
    await settle(tester);
    expect(find.byKey(const ValueKey('computer-box/c1')), findsNothing);
  });

  testWidgets("an agent's settings: Computer moves it, saying which of its "
      'secrets will be used there; Save places it', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final workspace = _workspace();
    workspace.vault.secrets[0].grants.add(SecretGrant(agentId: 'home'));
    workspace.agents.first
      ..folderGit = true
      ..extensions.add(AgentExtension(id: 'tree', enabled: true));
    final harness = Harness(workspace);
    await harness.show(tester, size: const Size(1200, 1600));
    await settle(tester);
    unawaited(
      showModal(
        tester.element(find.byType(Sidebar).first),
        (context, close) =>
            AgentSettingsForm(agent: workspace.agents.first, close: close),
      ),
    );
    await settle(tester);
    expect(find.text('Computer'), findsOneWidget);
    tester
        .widget<Select<String>>(
          find.descendant(
            of: find.byType(ComputerField),
            matching: find.byType(Select<String>),
          ),
        )
        .onChanged('c1');
    await settle(tester);
    expect(
      find.text(
        'Its commands run on build-box from then on. Its conversation stays '
        "here. Its checkout goes there too, with the repository's history. "
        'Its secrets AWS and PIN are used on build-box too.',
      ),
      findsOneWidget,
    );
    await tester.tap(find.text('Save'));
    await settle(tester);
    final placed = harness.backend.sent
        .where((m) => m.hasPlaceAgent())
        .single
        .placeAgent;
    expect((placed.agentId, placed.computerId), ('home', 'c1'));
    expect(harness.backend.sent.where((m) => m.hasUpdateAgent()), isEmpty);
  });

  testWidgets("an agent being moved says how far it got, and why it couldn't", (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final workspace = _workspace();
    workspace.agents.first.placement = Placement(
      computerId: 'c1',
      stage: PlacementStage.PLACEMENT_STAGE_COPYING,
    );
    final harness = Harness(workspace);
    await harness.show(tester, size: const Size(1200, 1600));
    await settle(tester);
    unawaited(
      showModal(
        tester.element(find.byType(Sidebar).first),
        (context, close) => AgentSettingsForm(
          agent: harness.backend.workspace.workspace.agents.first,
          close: close,
        ),
      ),
    );
    await settle(tester);
    expect(
      find.text('Moving June to build-box: copying files…'),
      findsOneWidget,
    );
    harness.backend.workspace.apply(
      harness.backend.workspace.workspace.deepCopy()
        ..agents.first.placement = Placement(
          computerId: 'c1',
          stage: PlacementStage.PLACEMENT_STAGE_FAILED,
          error: 'build-box is offline',
        ),
    );
    await settle(tester);
    expect(
      find.text("Couldn't move June to build-box: build-box is offline"),
      findsOneWidget,
    );
  });

  for (final other in [false, true]) {
    testWidgets('New agent: Computer only once there is another computer, '
        'and Create puts it there (${other ? 'one' : 'none'})', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(
        _workspace(computers: other ? [_buildBox()] : []),
      );
      await harness.show(tester, size: const Size(1200, 1600));
      await settle(tester);
      unawaited(
        showModal(
          tester.element(find.byType(Sidebar).first),
          (context, close) => CreateAgentForm(projectId: 'p1', close: close),
        ),
      );
      await settle(tester);
      expect(find.byType(ComputerField), other ? findsOneWidget : findsNothing);
      if (!other) return;
      tester
          .widget<Select<String>>(
            find.descendant(
              of: find.byType(ComputerField),
              matching: find.byType(Select<String>),
            ),
          )
          .onChanged('c1');
      await tester.enterText(
        find
            .descendant(
              of: find.byType(CreateAgentForm),
              matching: find.byType(EditableText),
            )
            .first,
        'Mo',
      );
      await settle(tester);
      await tester.tap(find.text('Create'));
      await settle(tester);
      final created = harness.backend.sent
          .where((m) => m.hasCreateAgent())
          .single
          .createAgent;
      expect((created.name, created.computerId), ('Mo', 'c1'));
    });
  }

  testWidgets("a project's \"+\": once there is another computer, where the "
      'agent runs comes first: here asks Rivet, there opens New agent on it', (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final workspace = _workspace()..agents.insert(0, admin());
    final harness = selecting(workspace);
    await harness.show(tester, size: const Size(1200, 1600));
    await settle(tester);
    FocusManager.instance.highlightStrategy =
        FocusHighlightStrategy.alwaysTraditional;
    addTearDown(
      () => FocusManager.instance.highlightStrategy =
          FocusHighlightStrategy.automatic,
    );
    // All with the mouse, as a person does: the row's + shows only while
    // the pointer is over the row, so it's gone once the menu takes it.
    final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
    addTearDown(mouse.removePointer);
    Future<void> click(Finder target) async {
      await mouse.moveTo(tester.getCenter(target));
      await tester.pump();
      await mouse.down(tester.getCenter(target));
      await mouse.up();
      await settle(tester);
    }

    Future<void> plus() async {
      await mouse.moveTo(tester.getCenter(find.text('Factory').first));
      await tester.pump();
      await click(askRivetButtons().last);
    }

    await plus();
    expect(find.text('On mac-mini'), findsOneWidget);
    await click(find.text('On build-box'));
    expect(find.byType(CreateAgentForm), findsOneWidget);
    expect(
      tester.widget<ComputerField>(find.byType(ComputerField)).value,
      'c1',
    );
    await click(find.text('Cancel'));

    await plus();
    await click(find.text('On mac-mini'));
    expect(find.byType(CreateAgentForm), findsNothing);
    expect(harness.last.selectAgent.agentId, 'rivet');
  });

  testWidgets("a project's \"+\" with no other computer asks Rivet at once", (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final workspace = _workspace(computers: [])
      ..agents.removeWhere((a) => a.id == 'away')
      ..agents.insert(0, admin());
    final harness = selecting(workspace);
    await harness.show(tester, size: const Size(1200, 1600));
    await settle(tester);
    await tapProjectPlus(tester, 'Factory');
    expect(find.text('On mac-mini'), findsNothing);
    expect(harness.last.selectAgent.agentId, 'rivet');
  });

  test("Settings → Secrets: a secret given to an agent on another computer "
      'says where it is used', () {
    final workspace = _workspace();
    expect(computersUsing(workspace, workspace.vault.secrets[0]), [
      'build-box',
    ]);
    expect(computersUsing(workspace, workspace.vault.secrets[1]), isEmpty);
  });

  test('a move note names one secret as one', () {
    final workspace = _workspace();
    expect(
      placingNote(workspace, workspace.agents[1], _buildBox()),
      endsWith('Its secret AWS is used on build-box too.'),
    );
  });
}
