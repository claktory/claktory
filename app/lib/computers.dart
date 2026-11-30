// Agents on other computers: the computers this Claktory runs agents on
// (Workspace.computers), each joined by a worker that runs its agents'
// commands and files there while their conversations, and everything else
// about them, stay in this Claktory. Here: Settings → Computers (adding a
// computer, its state, Remove), the Computer field in New agent and an
// agent's settings, and the words the sidebar's box for each computer says.
import 'dart:async';

import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'command_card.dart' show CommandBlock;
import 'controls.dart';
import 'forms.dart';
import 'identity.dart';
import 'message_time.dart' show clockTime;
import 'mobile/drawer.dart' show largeText;
import 'mobile/input.dart' show InputKind;
import 'mobile/metrics.dart' show TypeScale;
import 'protocol/factory/v1/factory.pb.dart';
import 'resources.dart' show MachineGauges, formatBytes;
import 'scope.dart';
import 'settings_shell.dart' show SettingAnchor;
import 'settings_view.dart' show SettingRequests;
import 'usage.dart' show formatAge;
import 'visible_codes.dart' show nameInText;

/// The computer [id] names, if this Claktory has it.
Computer? computerById(Workspace workspace, String id) {
  if (id.isEmpty) return null;
  for (final computer in workspace.computers) {
    if (computer.id == id) return computer;
  }
  return null;
}

/// The computer [agent] works on; null for the one Claktory runs on.
Computer? computerOf(Workspace workspace, Agent agent) =>
    computerById(workspace, agent.computerId);

/// A computer's name as text shows it: it says it itself, so nothing in it
/// can turn the words around it.
String computerName(Computer computer) => nameInText(computer.name);

/// The computer Claktory itself runs on, by name where it has one.
String homeComputer(Workspace workspace) => workspace.remote.machine.isEmpty
    ? "Claktory's own computer"
    : nameInText(workspace.remote.machine);

/// Whether [computer] can run its agents' commands now.
bool computerConnected(Computer computer) =>
    computer.state == ComputerState.COMPUTER_STATE_CONNECTED;

/// What a computer is doing, in a few words: "Connected", "Offline since
/// 14:02", "Waiting for it to join", "Couldn't join over ssh".
String computerStateText(Computer computer, {bool h24 = true}) {
  if (computer.problem == ComputerProblem.COMPUTER_PROBLEM_NO_CONTAINMENT &&
      computer.state != ComputerState.COMPUTER_STATE_REMOVING) {
    return "Can't take agents: it can't contain their commands";
  }
  // Connected while it fetches the new version, then offline for a moment
  // as it starts again on it.
  if (computer.updatingTo.isNotEmpty &&
      computer.state != ComputerState.COMPUTER_STATE_REMOVING) {
    return 'Updating to ${nameInText(computer.updatingTo)}…';
  }
  return switch (computer.state) {
    ComputerState.COMPUTER_STATE_CONNECTED =>
      computer.updateCommand.isEmpty
          ? 'Connected'
          : 'Needs one line run there to update',
    ComputerState.COMPUTER_STATE_JOINING =>
      computer.problem == ComputerProblem.COMPUTER_PROBLEM_JOIN_EXPIRED
          ? 'The command to join it expired'
          // Why is said under it, with Join over ssh to try again.
          : !computer.sshJoining && computer.sshError.isNotEmpty
          ? "Couldn't join over ssh"
          : 'Waiting for it to join',
    ComputerState.COMPUTER_STATE_REMOVING =>
      'Removing: bringing its agents back',
    ComputerState.COMPUTER_STATE_OFFLINE => switch (computer.problem) {
      // Its worker updates itself, unless it needs a line run there.
      ComputerProblem.COMPUTER_PROBLEM_OLDER_VERSION
          when computer.updateCommand.isEmpty =>
        'Offline: updating Claktory there',
      ComputerProblem.COMPUTER_PROBLEM_NEWER_VERSION =>
        'Offline: it has a newer version of Claktory. Update this one.',
      _ when computer.lastSeenMs > 0 =>
        'Offline since ${clockTime(computer.lastSeenMs.toInt(), h24: h24)}',
      _ => 'Offline',
    },
    _ => 'Offline',
  };
}

/// A computer's state in a word or two, on its box in the sidebar, as
/// [computerStateText] says it at length: "Connected", "Needs updating",
/// "Updating", "Offline", "Joining", "Removing", "Can't take agents".
String computerBoxState(Computer computer) =>
    switch (computerBoxSays(computer)) {
      ComputerBox.cantTakeAgents => "Can't take agents",
      ComputerBox.updating => 'Updating',
      ComputerBox.connected => 'Connected',
      ComputerBox.needsUpdating => 'Needs updating',
      ComputerBox.joining => 'Joining',
      ComputerBox.removing => 'Removing',
      ComputerBox.offline => 'Offline',
    };

/// What a computer's box in the sidebar says of it.
enum ComputerBox {
  cantTakeAgents,
  updating,
  connected,

  /// Connected, but it updates only once a line is run there.
  needsUpdating,
  joining,
  removing,

  /// Out of reach, not for an update of its own: said in red.
  offline,
}

/// [computer]'s [ComputerBox]: one updating itself is updating, offline or
/// not, while it starts again on the new version.
ComputerBox computerBoxSays(Computer computer) {
  final removing = computer.state == ComputerState.COMPUTER_STATE_REMOVING;
  if (computer.problem == ComputerProblem.COMPUTER_PROBLEM_NO_CONTAINMENT &&
      !removing) {
    return ComputerBox.cantTakeAgents;
  }
  if (computer.updatingTo.isNotEmpty && !removing) return ComputerBox.updating;
  return switch (computer.state) {
    ComputerState.COMPUTER_STATE_CONNECTED =>
      computer.updateCommand.isEmpty
          ? ComputerBox.connected
          : ComputerBox.needsUpdating,
    ComputerState.COMPUTER_STATE_JOINING => ComputerBox.joining,
    ComputerState.COMPUTER_STATE_REMOVING => ComputerBox.removing,
    ComputerState.COMPUTER_STATE_OFFLINE
        when computer.problem ==
                ComputerProblem.COMPUTER_PROBLEM_OLDER_VERSION &&
            computer.updateCommand.isEmpty =>
      ComputerBox.updating,
    _ => ComputerBox.offline,
  };
}

/// The agents [computer] runs.
List<Agent> agentsOn(Workspace workspace, Computer computer) => [
  for (final agent in workspace.agents)
    if (agent.computerId == computer.id) agent,
];

/// The computers whose agents were given [secret], by name: where its
/// value is used.
List<String> computersUsing(Workspace workspace, SecretInfo secret) {
  final names = <String>[];
  for (final grant in secret.grants) {
    for (final agent in workspace.agents) {
      if (agent.id != grant.agentId) continue;
      final computer = computerOf(workspace, agent);
      if (computer != null && !names.contains(computer.name)) {
        names.add(computer.name);
      }
    }
  }
  return [for (final name in names) nameInText(name)];
}

/// The names of the secrets [agentId] was given.
List<String> secretsOf(Workspace workspace, String agentId) => [
  for (final secret in workspace.vault.secrets)
    if (secret.grants.any((grant) => grant.agentId == agentId))
      nameInText(secret.name),
];

/// "AWS", "AWS and PIN", "AWS, PIN and SSH".
String _andList(List<String> items) => items.length < 2
    ? items.join()
    : '${items.sublist(0, items.length - 1).join(', ')} and ${items.last}';

/// What moving [agent] to [computer] does, under the Computer field: where
/// it works from then on, and which of its secrets go with its commands.
String placingNote(Workspace workspace, Agent? agent, Computer? computer) {
  final where = computer == null
      ? homeComputer(workspace)
      : computerName(computer);
  final secrets = agent == null
      ? const <String>[]
      : secretsOf(workspace, agent.id);
  final checkout =
      agent != null &&
      agent.folderGit &&
      agent.extensions.any((e) => e.id == 'tree' && e.enabled);
  // What it makes outside a checkout of its own isn't copied home.
  final staysThere = agent != null && computer != null && !checkout;
  return [
    if (agent == null)
      'Its folder and checkout are made on $where, and its commands run '
          'there. Its conversation stays here.'
    else
      'Its commands run on $where from then on. Its conversation stays '
          'here.',
    if (checkout) "Its checkout goes there too, with the repository's history.",
    if (staysThere)
      'Files ${agent.name} makes stay on $where. ${agent.name} can still '
          "reach your project's folders here by name.",
    if (computer != null && secrets.isNotEmpty)
      secrets.length == 1
          ? 'Its secret ${secrets.single} is used on $where too.'
          : 'Its secrets ${_andList(secrets)} are used on $where too.',
  ].join(' ');
}

/// Where [agent] is being moved, and how far it got, while it is.
String? placementText(Workspace workspace, Agent agent) {
  if (!agent.hasPlacement()) return null;
  final placement = agent.placement;
  final target = computerById(workspace, placement.computerId);
  final where = target == null ? homeComputer(workspace) : computerName(target);
  return switch (placement.stage) {
    PlacementStage.PLACEMENT_STAGE_FAILED =>
      placement.error.isEmpty
          ? "Couldn't move ${agent.name} to $where."
          : "Couldn't move ${agent.name} to $where: ${placement.error}",
    PlacementStage.PLACEMENT_STAGE_COPYING =>
      'Moving ${agent.name} to $where: copying files…',
    PlacementStage.PLACEMENT_STAGE_STARTING =>
      'Moving ${agent.name} to $where: starting there…',
    _ => 'Moving ${agent.name} to $where…',
  };
}

/// The Computer field of New agent and an agent's settings: where it
/// works, this Claktory's own computer or one of the others, with what a
/// change does under it. Shown only once this Claktory has another
/// computer.
class ComputerField extends StatelessWidget {
  const ComputerField({
    super.key,
    required this.workspace,
    required this.value,
    required this.onChanged,
    this.agent,
  });

  final Workspace workspace;

  /// The computer chosen; empty for Claktory's own.
  final String value;
  final ValueChanged<String> onChanged;

  /// The agent being changed; null for a new one.
  final Agent? agent;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final agent = this.agent;
    final moving = agent == null ? null : placementText(workspace, agent);
    final changed = agent != null && value != agent.computerId;
    final failed =
        agent != null &&
        agent.hasPlacement() &&
        agent.placement.stage == PlacementStage.PLACEMENT_STAGE_FAILED;
    return Field(
      label: 'Computer',
      note: changed
          ? placingNote(workspace, agent, computerById(workspace, value))
          : moving == null
          ? 'Where its commands run and its files are.'
          : null,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Select<String>(
            value: computerById(workspace, value) == null ? '' : value,
            options: [
              SelectOption('', homeComputer(workspace)),
              for (final computer in workspace.computers)
                if (computer.state != ComputerState.COMPUTER_STATE_REMOVING)
                  SelectOption(
                    computer.id,
                    computerConnected(computer)
                        ? computerName(computer)
                        : '${computerName(computer)} · '
                              '${computerStateText(computer)}',
                  ),
            ],
            onChanged: onChanged,
          ),
          if (moving != null && !changed) ...[
            const SizedBox(height: Space.xs),
            Text(
              moving,
              style: TypeScale.of(context).caption
                  .copyWith(color: failed ? palette.danger : palette.textMuted),
            ),
          ],
        ],
      ),
    );
  }
}

/// Settings → Computers: the computers this Claktory runs agents on, each
/// with its state and Remove, and Add a computer….
class ComputersSettings extends StatefulWidget {
  const ComputersSettings({super.key, required this.workspace});

  final Workspace workspace;

  @override
  State<ComputersSettings> createState() => _ComputersSettingsState();
}

class _ComputersSettingsState extends State<ComputersSettings>
    with SettingRequests {
  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final computers = widget.workspace.computers;
    final now = DateTime.now();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          'Run agents on another Mac or Linux computer, such as a build '
          'server. Their conversations stay in this Claktory.',
          style: type.body.copyWith(color: palette.textMuted),
        ),
        const SizedBox(height: Space.m),
        if (computers.isEmpty)
          Text(
            'No computers yet.',
            style: type.body.copyWith(color: palette.textFaint),
          ),
        for (final computer in computers)
          SettingAnchor(
            key: ValueKey(computer.id),
            id: 'computer:${computer.id}',
            child: _ComputerRow(
              computer: computer,
              workspace: widget.workspace,
              now: now,
            ),
          ),
        failureLine(palette),
        const SizedBox(height: Space.m),
        SettingAnchor(
          id: 'add-computer',
          child: Align(
            alignment: Alignment.centerLeft,
            child: Button(
              label: 'Add a computer…',
              onPressed: () => showModal(
                context,
                (context, close) => AddComputerForm(close: close),
              ),
            ),
          ),
        ),
      ],
    );
  }
}

/// A computer in Settings → Computers: its state, what it runs, the command
/// that joins it while it waits to, and Remove.
class _ComputerRow extends StatefulWidget {
  const _ComputerRow({
    required this.computer,
    required this.workspace,
    required this.now,
  });

  final Computer computer;
  final Workspace workspace;
  final DateTime now;

  @override
  State<_ComputerRow> createState() => _ComputerRowState();
}

class _ComputerRowState extends State<_ComputerRow> with SettingRequests {
  /// Till its join code runs out, when Join over ssh goes.
  Timer? _expiring;

  @override
  void initState() {
    super.initState();
    _watchExpiry();
  }

  @override
  void didUpdateWidget(_ComputerRow old) {
    super.didUpdateWidget(old);
    if (old.computer.joinExpiresMs != widget.computer.joinExpiresMs) {
      _watchExpiry();
    }
  }

  @override
  void dispose() {
    _expiring?.cancel();
    super.dispose();
  }

  void _watchExpiry() {
    _expiring?.cancel();
    final left =
        widget.computer.joinExpiresMs.toInt() -
        DateTime.now().millisecondsSinceEpoch;
    _expiring = left <= 0
        ? null
        : Timer(Duration(milliseconds: left), () {
            if (mounted) setState(() {});
          });
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final computer = widget.computer;
    final agents = agentsOn(widget.workspace, computer);
    final connected = computerConnected(computer);
    final details = [
      computerStateText(computer),
      if (!connected &&
          computer.state == ComputerState.COMPUTER_STATE_OFFLINE &&
          computer.lastSeenMs > 0)
        'last seen ${formatAge(computer.lastSeenMs.toInt(), widget.now)}',
      if (computer.hostName.isNotEmpty && computer.hostName != computer.name)
        nameInText(computer.hostName),
      if (computer.os.isNotEmpty) nameInText(computer.os),
      if (computer.diskFreeBytes > 0)
        '${formatBytes(Int64(computer.diskFreeBytes.toInt()))} free',
      agents.isEmpty
          ? 'No agents'
          : agents.length == 1
          ? '1 agent'
          : '${agents.length} agents',
    ].join(' · ');
    final removing = computer.state == ComputerState.COMPUTER_STATE_REMOVING;
    // A host is removed and joined only by whoever may deploy, which seeing
    // its row (with the Claktory's custody) doesn't mean.
    final manages =
        computer.role != ComputerRole.COMPUTER_ROLE_HOST ||
        mayAddHosts(widget.workspace);
    final remove = Button(
      label: 'Remove…',
      danger: true,
      onPressed: removing
          ? null
          : () => confirmRemoveComputer(
              context,
              widget.workspace,
              computer,
              run: run,
            ),
    );
    final joining = computer.state == ComputerState.COMPUTER_STATE_JOINING;
    return Container(
      padding: const EdgeInsets.symmetric(vertical: Space.s),
      decoration: BoxDecoration(
        border: Border(bottom: BorderSide(color: palette.hairline)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              SizedBox(
                width: Space.l,
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: Dot(
                    color: connected ? palette.signal : palette.textFaint,
                  ),
                ),
              ),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      computerName(computer),
                      style: type.label.copyWith(color: palette.text),
                    ),
                    const SizedBox(height: 2),
                    Text(
                      details,
                      style: type.caption.copyWith(
                        color: connected
                            ? palette.textMuted
                            : palette.textFaint,
                      ),
                    ),
                  ],
                ),
              ),
              if (manages && !largeText(context)) ...[
                const SizedBox(width: Space.m),
                remove,
              ],
            ],
          ),
          if (computer.hasMachine())
            Padding(
              padding: const EdgeInsets.only(left: Space.l - Space.s),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  MachineGauges(
                    machine: computer.machine,
                    settings: widget.workspace.settings,
                  ),
                  if (computer.sampledMs > 0)
                    Padding(
                      padding: const EdgeInsets.symmetric(horizontal: Space.s),
                      child: Text(
                        'Updated at ${clockTime(computer.sampledMs.toInt())}, '
                        'every minute',
                        style: type.caption.copyWith(color: palette.textFaint),
                      ),
                    ),
                ],
              ),
            ),
          if (joining && manages)
            Padding(
              padding: const EdgeInsets.only(left: Space.l, top: Space.s),
              child: Wrap(
                spacing: Space.s,
                runSpacing: Space.s,
                children: [
                  // Once its code ran out, Show the command… makes a new one
                  // and offers Join over ssh with it.
                  if (computer.ssh.isNotEmpty &&
                      !joinExpired(
                        computer,
                        computer.joinExpiresMs.toInt(),
                        DateTime.now(),
                      ))
                    Button(
                      label: 'Join over ssh',
                      onPressed: computer.sshJoining
                          ? null
                          : () => run(
                              () =>
                                  AppScope.of(context)
                                      .joinComputerOverSsh(computer.id),
                            ),
                    ),
                  // The command carries a code, so it's never kept: a new
                  // one each time it's shown, the one before stopping.
                  Button(
                    label: 'Show the command…',
                    onPressed: () => showModal(
                      context,
                      (context, close) =>
                          JoinComputer(computerId: computer.id, close: close),
                    ),
                  ),
                ],
              ),
            ),
          if (joining && computer.sshJoining)
            Padding(
              padding: const EdgeInsets.only(left: Space.l, top: Space.xs),
              child: Text(
                'Joining over ssh…',
                style: type.caption.copyWith(color: palette.textMuted),
              ),
            ),
          if (joining && !computer.sshJoining && computer.sshError.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(left: Space.l, top: Space.xs),
              child: SshError(computer.sshError),
            ),
          if (computer.updateFailed.isNotEmpty && computer.updatingTo.isEmpty)
            Padding(
              padding: const EdgeInsets.only(left: Space.l, top: Space.xs),
              child: Text(
                updateFailedText(computer),
                style: type.caption.copyWith(color: palette.danger),
              ),
            ),
          if (computer.updateCommand.isNotEmpty && computer.updatingTo.isEmpty)
            Padding(
              padding: const EdgeInsets.only(left: Space.l, top: Space.s),
              child: UpdateCommand(computer: computer),
            ),
          if (manages && largeText(context))
            Padding(
              padding: const EdgeInsets.only(left: Space.l, top: Space.s),
              child: Align(alignment: Alignment.centerLeft, child: remove),
            ),
          failureLine(palette),
        ],
      ),
    );
  }
}

/// Why the last Join over ssh failed, in full: Claktory's sentence, then
/// the end of what ssh said, as ssh printed it.
class SshError extends StatelessWidget {
  const SshError(this.text, {super.key});

  final String text;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final split = text.indexOf('\n\n');
    final why = split < 0 ? text : text.substring(0, split);
    final said = split < 0 ? '' : text.substring(split + 2).trimRight();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(why, style: type.caption.copyWith(color: palette.danger)),
        if (said.isNotEmpty) ...[
          const SizedBox(height: Space.xs),
          Text(said, style: TextStyles.code.copyWith(color: palette.textMuted)),
        ],
      ],
    );
  }
}

/// What to run on a computer that waits to join, with Copy, and until
/// when it works.
class JoinCommand extends StatelessWidget {
  const JoinCommand({super.key, required this.computer, required this.join});

  final Computer computer;
  final ComputerJoin join;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final expires = join.expiresMs.toInt();
    final expired = joinExpired(computer, expires, DateTime.now());
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          computer.role == ComputerRole.COMPUTER_ROLE_HOST
              ? 'Run this in a terminal on ${computerName(computer)}, as the '
                    'user its Claktories should run as (not root):'
              : 'Run this in a terminal on ${computerName(computer)}, as the '
                    'user agents should work as (not root):',
          style: type.caption.copyWith(color: palette.textMuted),
        ),
        const SizedBox(height: Space.xs),
        CommandBlock(join.command, label: 'Copy command'),
        if (expires > 0) ...[
          const SizedBox(height: Space.xs),
          Text(
            expired
                ? 'This command expired. Close this and choose Show the '
                      'command… for a new one.'
                : 'It works once, until ${clockTime(expires)}.',
            style: type.caption.copyWith(
              color: expired ? palette.danger : palette.textFaint,
            ),
          ),
        ],
      ],
    );
  }
}

/// Why [computer]'s last update failed, in its worker's words, and that it
/// carries on as it is.
String updateFailedText(Computer computer) {
  final reason = computer.updateFailed.trim();
  final said = RegExp(r'[.!?]$').hasMatch(reason) ? reason : '$reason.';
  final on = computer.version.isEmpty
      ? 'the version it has'
      : nameInText(computer.version);
  return "Couldn't update: $said ${computerName(computer)} keeps working on "
      '$on.';
}

/// The line that updates [computer]'s Claktory to this one's version,
/// with Copy: for one whose worker doesn't update itself.
class UpdateCommand extends StatelessWidget {
  const UpdateCommand({super.key, required this.computer});

  final Computer computer;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          'To update ${computerName(computer)}, run this line in a terminal '
          'there, as the user its agents work as. Its agents keep working '
          'meanwhile.',
          style: type.caption.copyWith(color: palette.textMuted),
        ),
        const SizedBox(height: Space.xs),
        CommandBlock(computer.updateCommand, label: 'Copy line'),
      ],
    );
  }
}

/// Whether [computer]'s join code ran out, so its command and Join over
/// ssh can only be refused: [expiresMs] is when, by [now].
bool joinExpired(Computer computer, int expiresMs, DateTime now) =>
    computer.problem == ComputerProblem.COMPUTER_PROBLEM_JOIN_EXPIRED ||
    (expiresMs > 0 && now.millisecondsSinceEpoch >= expiresMs);

/// Removes [computer] once the person says so: its agents come back to
/// Claktory's own computer first, and their files there stay there.
void confirmRemoveComputer(
  BuildContext context,
  Workspace workspace,
  Computer computer, {
  required Future<void> Function(Future<void> Function() request) run,
}) {
  final backend = AppScope.of(context);
  final name = computerName(computer);
  final agents = agentsOn(workspace, computer);
  showModal(
    context,
    (context, close) => FormFrame(
      title: 'Remove $name?',
      body: [
        if (agents.length == 1)
          'Its agent comes back to ${homeComputer(workspace)} first and '
              'carries on there.'
        else if (agents.isNotEmpty)
          'Its ${agents.length} agents come back to '
              '${homeComputer(workspace)} first and carry on there.',
        'Files on $name stay there: Claktory doesn\'t delete them.',
        'To use $name again, add it again.',
      ].join(' '),
      fields: const [],
      error: null,
      submitLabel: 'Remove',
      onSubmit: () {
        close();
        unawaited(run(() => backend.removeComputer(computer.id)));
      },
      onCancel: close,
    ),
  );
}

/// Whether the person here may add a host (the organization's deploy
/// permission, as this connection's request would be judged): a personal
/// Claktory's owner holds everything.
bool mayAddHosts(Workspace workspace) =>
    !workspace.hasOrg() || workspace.org.mayDeploy;

/// Add a computer: its name, as a worker or (where the person may deploy)
/// a host, and optionally where to reach it over ssh; then what to run
/// there, until it joins.
class AddComputerForm extends StatefulWidget {
  const AddComputerForm({super.key, required this.close});

  final VoidCallback close;

  @override
  State<AddComputerForm> createState() => _AddComputerFormState();
}

class _AddComputerFormState extends State<AddComputerForm> {
  final _name = TextEditingController();
  final _ssh = TextEditingController();
  var _overSsh = false;
  var _host = false;
  var _adding = false;
  String? _error;

  /// The computer added and what joins it, once it's added; kept only
  /// while this shows, since it carries a code.
  ComputerJoin? _added;

  /// It was added to be joined over ssh.
  var _sshAsked = false;

  @override
  void dispose() {
    _name.dispose();
    _ssh.dispose();
    super.dispose();
  }

  Future<void> _add() async {
    final name = _name.text.trim();
    final ssh = _overSsh ? _ssh.text.trim() : '';
    if (name.isEmpty || _adding || (_overSsh && ssh.isEmpty)) return;
    setState(() {
      _adding = true;
      _error = null;
    });
    try {
      final join = await AppScope.of(context)
          .addComputer(name, ssh: ssh, host: _host);
      if (!mounted) return;
      setState(() {
        _added = join;
        _sshAsked = ssh.isNotEmpty;
      });
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
    } finally {
      if (mounted) setState(() => _adding = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final store = AppScope.of(context).workspace;
    return ListenableBuilder(
      listenable: Listenable.merge([store, _name, _ssh]),
      builder: (context, _) {
        if (_added case final added?) {
          return _JoinView(
            computer: computerById(store.workspace, added.computerId),
            join: added,
            overSsh: _sshAsked,
            close: widget.close,
            added: (name: _name.text.trim(), host: _host),
          );
        }
        final name = _name.text.trim();
        final hosts = mayAddHosts(store.workspace);
        final host = hosts && _host;
        return FormFrame(
          title: 'Add a computer',
          body: host
              ? 'A Linux server you can reach, with Podman or Docker. '
                    'Claktory gives you a command to run there once.'
              : 'A Mac or Linux computer you can reach. Claktory gives you a '
                    'command to run there, once.',
          error: _error,
          submitLabel: 'Add',
          onSubmit:
              name.isEmpty || _adding || (_overSsh && _ssh.text.trim().isEmpty)
              ? null
              : _add,
          onCancel: widget.close,
          fields: [
            Field(
              label: 'Name',
              child: TextField(
                controller: _name,
                autofocus: true,
                placeholder: host ? 'Such as rack-one' : 'Such as build-box',
                kind: InputKind.text,
                onSubmitted: (_) => _add(),
              ),
            ),
            if (hosts)
              _Switch(
                label: 'Runs Claktories, not agents',
                note:
                    'It runs whole Claktories in containers, such as your '
                    "organization's, and never runs agents.",
                value: _host,
                onChanged: (on) => setState(() => _host = on),
              ),
            // Spaced as a field is; its words turn it over too.
            Padding(
              padding: const EdgeInsets.only(bottom: Space.l),
              child: ToggleTap(
                value: _overSsh,
                onChanged: (on) => setState(() => _overSsh = on),
                child: Row(
                  children: [
                    Expanded(
                      child: Text(
                        'Run it over ssh for me',
                        style: TypeScale.of(context).body
                            .copyWith(color: Palette.of(context).text),
                      ),
                    ),
                    const SizedBox(width: Space.m),
                    Toggle(
                      value: _overSsh,
                      label: 'Run it over ssh for me',
                      onChanged: (on) => setState(() => _overSsh = on),
                    ),
                  ],
                ),
              ),
            ),
            if (_overSsh)
              Field(
                label: 'ssh to',
                note:
                    "As you'd type it after ssh, such as matt@build-box. "
                    'Claktory signs in with your ssh keys, and only to a '
                    "computer you've connected to with ssh before.",
                child: TextField(
                  controller: _ssh,
                  placeholder: 'user@host',
                  kind: InputKind.text,
                  onSubmitted: (_) => _add(),
                ),
              ),
          ],
        );
      },
    );
  }
}

/// A choice in Add a computer: its words, which turn it over too, a
/// [Toggle] at the end, and a [note] under them; spaced as a field is.
class _Switch extends StatelessWidget {
  const _Switch({
    required this.label,
    required this.note,
    required this.value,
    required this.onChanged,
  });

  final String label;
  final String note;
  final bool value;
  final ValueChanged<bool> onChanged;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.l),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ToggleTap(
            value: value,
            onChanged: onChanged,
            child: Row(
              children: [
                Expanded(
                  child: Text(
                    label,
                    style: type.body.copyWith(color: palette.text),
                  ),
                ),
                const SizedBox(width: Space.m),
                Toggle(value: value, label: label, onChanged: onChanged),
              ],
            ),
          ),
          const SizedBox(height: Space.xs),
          Text(note, style: type.caption.copyWith(color: palette.textMuted)),
        ],
      ),
    );
  }
}

/// What joins a computer just added from an agent's request, [join]: the
/// command to run there, until it joins. Kept only while it shows, since
/// it carries a code.
Future<void> showJoinCommand(BuildContext context, ComputerJoin join) =>
    showModal(
      context,
      (context, close) => ListenableBuilder(
        listenable: AppScope.of(context).workspace,
        builder: (context, _) => _JoinView(
          computer: computerById(
            AppScope.of(context).workspace.workspace,
            join.computerId,
          ),
          join: join,
          overSsh: false,
          close: close,
        ),
      ),
    );

/// A new command to join [computerId], in a dialog: the one before stops
/// working.
Future<void> showNewJoinCommand(BuildContext context, String computerId) =>
    showModal(
      context,
      (context, close) => JoinComputer(computerId: computerId, close: close),
    );

/// A computer that waits to join: a new command to run there (the one
/// before stops working), until it joins.
class JoinComputer extends StatefulWidget {
  const JoinComputer({
    super.key,
    required this.computerId,
    required this.close,
  });

  final String computerId;
  final VoidCallback close;

  @override
  State<JoinComputer> createState() => _JoinComputerState();
}

class _JoinComputerState extends State<JoinComputer> {
  ComputerJoin? _join;
  String? _error;

  @override
  void initState() {
    super.initState();
    unawaited(_ask());
  }

  Future<void> _ask() async {
    try {
      final join = await AppScope.of(context).newJoinCommand(widget.computerId);
      if (mounted) setState(() => _join = join);
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
    }
  }

  @override
  Widget build(BuildContext context) {
    final store = AppScope.of(context).workspace;
    return ListenableBuilder(
      listenable: store,
      builder: (context, _) {
        final computer = computerById(store.workspace, widget.computerId);
        final join = _join;
        if (join == null || _error != null) {
          return FormFrame(
            title: computer == null
                ? 'Join a computer'
                : 'Join ${computerName(computer)}',
            body: _error == null ? 'Getting a command…' : null,
            error: _error,
            fields: const [],
            submitLabel: 'Done',
            onSubmit: widget.close,
            onCancel: widget.close,
            cancelLabel: null,
          );
        }
        return _JoinView(
          computer: computer,
          join: join,
          overSsh: false,
          close: widget.close,
        );
      },
    );
  }
}

/// What joins [computer]: the command to run there, or that the request to
/// run it over ssh waits in Needs you; then that it joined.
class _JoinView extends StatefulWidget {
  const _JoinView({
    required this.computer,
    required this.join,
    required this.overSsh,
    required this.close,
    this.added,
  });

  /// Null once it's removed, or while this Claktory hasn't shown it.
  final Computer? computer;
  final ComputerJoin join;

  /// What Add a computer added, its name and whether as a host: what the
  /// command is for while the computer itself isn't in the Workspace (a
  /// host, to someone who may deploy but holds no custody).
  final ({String name, bool host})? added;

  /// Added with Run it over ssh for me on: Claktory runs the command over
  /// ssh at once, the person's Add having asked for it.
  final bool overSsh;
  final VoidCallback close;

  @override
  State<_JoinView> createState() => _JoinViewState();
}

class _JoinViewState extends State<_JoinView> with SettingRequests {
  /// The computer has been in the Workspace: gone now, it was removed.
  late var _seen = widget.computer != null;

  @override
  void didUpdateWidget(_JoinView old) {
    super.didUpdateWidget(old);
    if (widget.computer != null) _seen = true;
  }

  @override
  void initState() {
    super.initState();
    if (widget.overSsh) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) unawaited(_overSsh());
      });
    }
  }

  Future<void> _overSsh() => run(
    () => AppScope.of(context).joinComputerOverSsh(widget.join.computerId),
  );

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final added = widget.added;
    // Not shown here yet: what was added, waiting to join.
    final computer =
        widget.computer ??
        (_seen || added == null
            ? null
            : Computer(
                id: widget.join.computerId,
                name: added.name,
                state: ComputerState.COMPUTER_STATE_JOINING,
                role: added.host ? ComputerRole.COMPUTER_ROLE_HOST : null,
              ));
    final host = computer?.role == ComputerRole.COMPUTER_ROLE_HOST;
    final joined =
        computer != null &&
        (computer.state == ComputerState.COMPUTER_STATE_CONNECTED ||
            computer.state == ComputerState.COMPUTER_STATE_OFFLINE);
    final waiting = computer != null && !joined;
    final ssh =
        waiting &&
        computer.ssh.isNotEmpty &&
        !joinExpired(computer, widget.join.expiresMs.toInt(), DateTime.now());
    return FormFrame(
      title: computer == null
          ? 'Add a computer'
          : joined
          ? '${computerName(computer)} joined'
          : 'Join ${computerName(computer)}',
      body: computer == null
          ? 'This computer was removed.'
          : joined
          ? host
                ? '${computerName(computer)} can run Claktories now.'
                : "You can put agents on it now, in New agent or an agent's "
                      'settings.'
          : null,
      error: null,
      submitLabel: 'Done',
      onSubmit: widget.close,
      onCancel: widget.close,
      cancelLabel: null,
      fields: [
        if (ssh) ...[
          Align(
            alignment: Alignment.centerLeft,
            child: Button(
              label: 'Join over ssh',
              onPressed: computer.sshJoining ? null : _overSsh,
            ),
          ),
          if (computer.sshJoining) ...[
            const SizedBox(height: Space.xs),
            Text(
              'Joining over ssh…',
              style: type.caption.copyWith(color: palette.textMuted),
            ),
          ] else if (computer.sshError.isNotEmpty) ...[
            const SizedBox(height: Space.xs),
            SshError(computer.sshError),
          ],
          failureLine(palette),
          const SizedBox(height: Space.m),
        ],
        if (waiting) ...[
          JoinCommand(computer: computer, join: widget.join),
          const SizedBox(height: Space.m),
          Text(
            computerStateText(computer),
            style: type.caption.copyWith(color: palette.textMuted),
          ),
        ],
      ],
    );
  }
}
