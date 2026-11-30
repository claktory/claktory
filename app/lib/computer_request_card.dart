import 'dart:async';

import 'package:flutter/widgets.dart';

import 'avatar.dart';
import 'backend.dart';
import 'card_answer.dart'
    show CardAnswer, PublishesAnswer, ReplyButton, noComment, wordsCantGoLine;
import 'characters/character.dart';
import 'computers.dart'
    show
        computerById,
        computerStateText,
        homeComputer,
        placementText,
        showJoinCommand,
        showNewJoinCommand;
import 'controls.dart';
import 'decision.dart'
    show CardAnswerBlock, CardLine, CardRow, CommentTyped, DecisionComment;
import 'dictation.dart' show cardWordsIn;
import 'extensions.dart' show logTime;
import 'identity.dart';
import 'mobile/metrics.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'selection.dart' show SelectableArea;
import 'tool_views.dart' show ShowMore;
import 'visible_codes.dart' show nameInText, proseCodes;

/// What a computer request asks, in a line: "Add build-box as a
/// computer?", "Move June to build-box?".
String computerRequestSummary(ComputerRequest request, Workspace workspace) =>
    request.kind == ComputerRequestKind.COMPUTER_REQUEST_KIND_PLACE
    ? 'Move ${_agentName(request.agentId, workspace)} to '
          '${nameInText(request.computerName)}?'
    : 'Add ${nameInText(request.name)} as a computer?';

String _agentName(String id, Workspace workspace) =>
    workspace.agents.where((agent) => agent.id == id).firstOrNull?.name ?? id;

/// "A", "A and B", "A, B and C".
String _andList(List<String> items) => items.length < 2
    ? items.join()
    : '${items.take(items.length - 1).join(', ')} and ${items.last}';

/// The last part of a path: "id_ed25519" for "~/.ssh/id_ed25519".
String _base(String path) {
  final parts = path.split('/').where((part) => part.isNotEmpty);
  return parts.isEmpty ? path : parts.last;
}

/// Where ssh goes for an ADD: "matt@build.example.com, port 22", and how,
/// through a jump host or the command in the person's ssh settings.
String computerRequestDestination(ComputerRequest request) {
  final host = request.sshUser.isEmpty
      ? request.sshHost
      : '${request.sshUser}@${request.sshHost}';
  final proxy = request.sshProxy.trim();
  return [
    host,
    if (request.sshPort > 0) ', port ${request.sshPort}',
    if (proxy.isEmpty)
      ''
    // A ProxyJump is hosts, never spaces; a ProxyCommand is a command line.
    else if (proxy.contains(RegExp(r'\s')))
      ', through the command in your ssh settings: $proxy'
    else
      ', through $proxy',
  ].join();
}

/// The keys ssh would sign in with: "id_ed25519, id_rsa, and your
/// ssh-agent"; empty when it would offer none.
String computerRequestSignIn(ComputerRequest request) {
  final keys = [for (final path in request.sshIdentities) _base(path)];
  if (keys.isEmpty) return request.sshAgent ? 'your ssh-agent' : '';
  return [keys.join(', '), if (request.sshAgent) ', and your ssh-agent'].join();
}

/// A host key's type as people read it: "ED25519" for "ssh-ed25519".
String _keyType(String type) => switch (type) {
  'ssh-ed25519' => 'ED25519',
  'ssh-rsa' => 'RSA',
  'ssh-dss' => 'DSA',
  'sk-ssh-ed25519@openssh.com' => 'ED25519-SK',
  _ when type.startsWith('sk-ecdsa-') => 'ECDSA-SK',
  _ when type.startsWith('ecdsa-') => 'ECDSA',
  _ => type,
};

/// What goes with the agent a PLACE moves: its checkouts, its secrets and
/// its uploads, each as a line.
List<String> computerRequestCarries(ComputerRequest request, String agent) {
  final repositories = [
    for (final path in request.repositories) nameInText(_base(path)),
  ];
  final secrets = [for (final name in request.secretNames) nameInText(name)];
  return [
    if (repositories.length == 1)
      'The checkout of ${repositories.single}, with its history'
    else if (repositories.isNotEmpty)
      'The checkouts of ${_andList(repositories)}, with their history',
    if (secrets.length == 1)
      'The secret $agent uses there: ${secrets.single}. '
          "It's sent for one command at a time and isn't kept there."
    else if (secrets.isNotEmpty)
      'The secrets $agent uses there: ${_andList(secrets)}. '
          "Each is sent for one command at a time and isn't kept there.",
    if (request.uploads) "$agent's uploaded files",
  ];
}

const _changedSince =
    'This changed since you read it, so nothing was done. A new request '
    'shows it as it is now.';

/// An agent's request to add a computer (computers_add) or to move an
/// agent onto one (computers_place), in its conversation, shown exactly as
/// approving it would do it: Claktory's warning first when the agent read
/// a web page, what the request does, fact by fact, then the agent's
/// reason, set apart, and Decline or Approve. The approval names what the
/// card showed (its digest), so a request changed since is refused and a
/// new card takes its place. An approved ADD without ssh opens the command
/// to run on the computer; until it joins, the card offers a new one.
class ComputerRequestCard extends StatefulWidget {
  const ComputerRequestCard(
    this.request, {
    super.key,
    required this.agentId,
    required this.seq,
  });

  final ComputerRequest request;

  /// Whose conversation shows it: the asker's.
  final String agentId;

  /// The entry's seq in that conversation.
  final int seq;

  @override
  State<ComputerRequestCard> createState() => _ComputerRequestCardState();
}

class _ComputerRequestCardState extends State<ComputerRequestCard>
    with PublishesAnswer {
  final _comment = TextEditingController();

  /// Which decision is on its way.
  bool? _deciding;
  String? _error;

  /// An approval was refused because the request changed since it showed.
  bool _changed = false;

  @override
  void dispose() {
    _comment.dispose();
    super.dispose();
  }

  bool get _pending =>
      widget.request.state ==
      ComputerRequestState.COMPUTER_REQUEST_STATE_PENDING;

  /// [reply]: the comment goes to the agent as the person's reply, and
  /// nothing is done. [reason]: the no's, from focus mode's dock.
  /// [rethrowing] for focus mode's keys: refused, it throws too.
  Future<void> _decide({
    required bool approve,
    bool reply = false,
    String? reason,
    bool rethrowing = false,
  }) async {
    if (_deciding != null) return;
    final backend = AppScope.of(context);
    if (!await cardWordsIn(this, _comment, rethrowing: rethrowing)) return;
    setState(() {
      _deciding = approve;
      _error = null;
    });
    try {
      final join = await backend.decideComputerRequest(
        widget.agentId,
        widget.seq,
        approve: approve,
        digest: widget.request.digest,
        comment: noComment(reason, _comment.text),
        reply: reply,
      );
      if (join != null && mounted) unawaited(showJoinCommand(context, join));
    } on RequestFailure catch (failure) {
      if (mounted) {
        final changed = failure.message.startsWith(
          'This changed since you read it',
        );
        setState(() {
          _changed = changed;
          _error = changed ? _changedSince : failure.message;
        });
      }
      if (rethrowing) rethrow;
    } finally {
      if (mounted) setState(() => _deciding = null);
    }
  }

  void _submit() => unawaited(_decide(approve: false, reply: true));

  @override
  CardAnswer? answerNow() {
    if (!_pending) return null;
    final busy = _deciding != null;
    final docked = bareInDock;
    return CardAnswer(
      key: 'agent:${widget.agentId}/${widget.seq}',
      docked: docked,
      field: docked ? _comment : null,
      yes: 'Approve',
      no: 'Decline',
      typed: _comment.text.trim().isNotEmpty,
      // It does exactly what it shows: words go only with Reply.
      wordsTakeYes: false,
      onReply: busy
          ? null
          : () => _decide(approve: false, reply: true, rethrowing: true),
      busy: busy,
      error: _error,
      onYes: busy ? null : () => _decide(approve: true, rethrowing: true),
      onSubmit: busy
          ? null
          : () => _decide(approve: false, reply: true, rethrowing: true),
      onNo: busy
          ? null
          : (reason) =>
                _decide(approve: false, reason: reason, rethrowing: true),
    );
  }

  @override
  Widget build(BuildContext context) {
    final store = AppScope.of(context).workspace;
    return ListenableBuilder(
      listenable: Listenable.merge([store, _comment]),
      builder: (context, _) {
        publishAnswer();
        return _card(context, store.workspace);
      },
    );
  }

  Widget _card(BuildContext context, Workspace workspace) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final request = widget.request;
    final asker =
        workspace.agents.where((a) => a.id == request.askerId).firstOrNull ??
        workspace.agents.where((a) => a.id == widget.agentId).firstOrNull;
    final color = agentColor(asker?.color ?? 'blue');
    final askerName = asker?.name ?? 'The agent';
    final pending = _pending;
    final muted =
        request.state == ComputerRequestState.COMPUTER_REQUEST_STATE_DECLINED ||
        request.state == ComputerRequestState.COMPUTER_REQUEST_STATE_REPLACED;
    final place =
        request.kind == ComputerRequestKind.COMPUTER_REQUEST_KIND_PLACE;
    final body = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (!bare) ...[
          Row(
            children: [
              if (asker != null) ...[
                AgentCharacter(agent: asker, size: 20),
                const SizedBox(width: Space.xs + 2),
              ],
              Flexible(
                child: Text(
                  '$askerName asks',
                  style: type.caption.copyWith(
                    color: color,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
            ],
          ),
          const SizedBox(height: Space.s),
        ],
        Text(
          computerRequestSummary(request, workspace),
          style: type.emphasis.copyWith(
            color: muted ? palette.textMuted : palette.text,
          ),
        ),
        const SizedBox(height: Space.s),
        // Whether to trust the request at all: Claktory's own warning,
        // before anything it asks, never folded.
        if (request.warning.isNotEmpty) ...[
          _WarningBox(request.warning),
          const SizedBox(height: Space.s),
        ],
        if (place)
          ..._place(palette, type, workspace)
        else
          ..._add(palette, type),
        if (request.reason.trim().isNotEmpty) ...[
          const SizedBox(height: Space.m),
          RequestReason(
            askerName: askerName,
            reason: proseCodes(request.reason.trim()),
            color: color,
          ),
        ],
        const SizedBox(height: Space.m),
        if (pending)
          ..._pendingRow(palette, type, askerName)
        else
          ..._decided(palette, type, color, workspace),
      ],
    );
    final card = bare
        ? body
        : Container(
            padding: const EdgeInsets.all(Space.l),
            decoration: BoxDecoration(
              color: color.withValues(alpha: 0.06),
              border: Border.all(
                color: color.withValues(alpha: pending ? 0.55 : 0.25),
              ),
              borderRadius: BorderRadius.circular(Radii.panel),
            ),
            child: body,
          );
    if (SelectionContainer.maybeOf(context) != null ||
        Overlay.maybeOf(context) == null) {
      return card;
    }
    return SelectableArea(child: card);
  }

  /// Adding a computer: how it joins, where ssh goes and with what, the
  /// host's key, and what joining installs there.
  List<Widget> _add(Palette palette, TypeScale type) {
    final request = widget.request;
    final name = nameInText(request.name);
    final signIn = computerRequestSignIn(request);
    final known = request.hostKey == ComputerHostKey.COMPUTER_HOST_KEY_KNOWN;
    final trusts = 'New: approving trusts this key for ${request.sshHost}.';
    final caption = type.caption.copyWith(color: palette.textMuted);
    return [
      Text(
        request.overSsh
            ? 'Claktory joins it over ssh for you.'
            : 'You run a command on $name yourself.',
        style: type.body.copyWith(color: palette.text),
      ),
      if (request.overSsh) ...[
        const SizedBox(height: Space.s),
        RequestFact('Asked for', request.sshTarget),
        RequestFact('Goes to', computerRequestDestination(request)),
        if (signIn.isNotEmpty)
          RequestFact(
            request.sshIdentities.isEmpty
                ? 'Signs in with'
                : 'Signs in with your ssh keys',
            signIn,
          ),
        if (request.hostKeyFingerprint.isNotEmpty) ...[
          // Read character by character against the host's own.
          RequestFact(
            'Host key',
            '${_keyType(request.hostKeyType)} ${request.hostKeyFingerprint}',
            mono: true,
          ),
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: Text(
              known ? "You've connected to it before." : trusts,
              style: caption,
            ),
          ),
        ],
      ],
      const SizedBox(height: Space.s),
      Text(
        request.overSsh && request.sshUser.isNotEmpty
            ? 'Joining installs this version of Claktory on $name as '
                  '${request.sshUser} (never as root) and keeps it running in '
                  'the background there.'
            : 'Joining installs this version of Claktory on $name and keeps '
                  'it running in the background there.',
        style: caption,
      ),
      const SizedBox(height: Space.xs),
      Text(
        'After that, moving an agent there takes a request of its own.',
        style: caption,
      ),
    ];
  }

  /// Moving an agent: from where to where, what goes with it, what stays,
  /// and whether the computer contains its commands.
  List<Widget> _place(Palette palette, TypeScale type, Workspace workspace) {
    final request = widget.request;
    final agent = _agentName(request.agentId, workspace);
    final to = nameInText(request.computerName);
    final host = request.computerHost;
    final from = request.fromComputerName.isEmpty
        ? homeComputer(workspace)
        : nameInText(request.fromComputerName);
    final carries = computerRequestCarries(request, agent);
    final line = type.body.copyWith(color: palette.text);
    return [
      Text(
        // Its host name is the computer's own word, never checked.
        host.isEmpty || host == request.computerName
            ? 'From $from to $to'
            : 'From $from to $to, which reports itself as $host',
        style: line,
      ),
      if (carries.isNotEmpty) ...[
        const SizedBox(height: Space.s),
        _Heading('What goes with $agent:'),
        for (final carried in carries)
          Padding(
            padding: const EdgeInsets.only(left: Space.xs, top: 2),
            child: Text('•  $carried', style: line),
          ),
      ],
      const SizedBox(height: Space.s),
      Text(
        "$agent's conversation, memory, checklist and database stay here.",
        style: type.caption.copyWith(color: palette.textMuted),
      ),
      if (!request.contained) ...[
        const SizedBox(height: Space.s),
        _WarningBox(
          "Agents' commands on $to aren't contained, so they can read "
          "Claktory's key there.",
        ),
      ],
    ];
  }

  List<Widget> _pendingRow(Palette palette, TypeScale type, String askerName) {
    final busy = _deciding != null;
    const exactly = 'Approving allows exactly this, and nothing more.';
    if (bareInDock) {
      return [
        Text(
          _error ?? exactly,
          style: type.caption.copyWith(
            color: _error == null ? palette.textMuted : palette.danger,
          ),
        ),
      ];
    }
    return [
      CardAnswerBlock(
        field: (focus) => DecisionComment(
          controller: _comment,
          focusNode: focus,
          agent: askerName,
          enabled: !busy,
          onSubmit: _submit,
          attach: ReplyButton(
            controller: _comment,
            onReply: busy ? null : _submit,
          ),
        ),
        row: CommentTyped(
          controller: _comment,
          builder: (context, typed) => CardRow(
            line: CardLine(
              _error ??
                  (_deciding != null
                      ? 'Sending…'
                      : typed
                      ? wordsCantGoLine('Approve')
                      : exactly),
              color: _error == null ? null : palette.danger,
            ),
            quiet: [
              Button(
                label: 'Decline',
                filled: true,
                onPressed: busy ? null : () => _decide(approve: false),
              ),
            ],
            primary: Button(
              label: 'Approve',
              primary: true,
              onPressed: busy || typed ? null : () => _decide(approve: true),
            ),
          ),
        ),
      ),
    ];
  }

  List<Widget> _decided(
    Palette palette,
    TypeScale type,
    Color color,
    Workspace workspace,
  ) {
    final request = widget.request;
    if (request.state == ComputerRequestState.COMPUTER_REQUEST_STATE_REPLACED) {
      return [
        Text(
          _changed ? _changedSince : 'Replaced by a newer request',
          style: type.caption.copyWith(color: palette.textMuted),
        ),
      ];
    }
    final decided = request.decidedMs.toInt();
    final (String said, Color tone) = switch (request.state) {
      ComputerRequestState.COMPUTER_REQUEST_STATE_APPROVED => (
        'Approved',
        color,
      ),
      ComputerRequestState.COMPUTER_REQUEST_STATE_FAILED => (
        request.error.isEmpty
            ? "Approved, but it couldn't be done"
            : "Approved, but it couldn't be done: ${request.error}",
        palette.danger,
      ),
      _ when request.replied => ('Replied', palette.textMuted),
      _ => ('Declined', palette.textMuted),
    };
    final approved =
        request.state == ComputerRequestState.COMPUTER_REQUEST_STATE_APPROVED;
    final computer = computerById(workspace, request.computerId);
    final agent = workspace.agents
        .where((a) => a.id == request.agentId)
        .firstOrNull;
    final place =
        request.kind == ComputerRequestKind.COMPUTER_REQUEST_KIND_PLACE;
    // How it goes since: the new computer joining, the agent moving.
    final since = !approved
        ? null
        : place
        ? (agent == null ? null : placementText(workspace, agent))
        : computer == null ||
              computer.state == ComputerState.COMPUTER_STATE_CONNECTED
        ? null
        : computerStateText(computer);
    final joining =
        approved &&
        !place &&
        !request.overSsh &&
        computer?.state == ComputerState.COMPUTER_STATE_JOINING;
    return [
      Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          const PersonAvatar(size: 16),
          const SizedBox(width: Space.xs + 2),
          Flexible(
            child: Text.rich(
              TextSpan(
                children: [
                  TextSpan(
                    text: said,
                    style: TextStyle(color: tone, fontWeight: FontWeight.w500),
                  ),
                  if (decided > 0)
                    TextSpan(
                      text:
                          ' · ${logTime(DateTime.fromMillisecondsSinceEpoch(decided))}',
                      style: TextStyle(color: palette.textFaint),
                    ),
                ],
              ),
              style: type.caption,
            ),
          ),
        ],
      ),
      if (since != null) ...[
        const SizedBox(height: Space.xs),
        Text(since, style: type.caption.copyWith(color: palette.textMuted)),
      ],
      if (approved &&
          !place &&
          computer != null &&
          computer.sshError.isNotEmpty)
        Padding(
          padding: const EdgeInsets.only(top: Space.xs),
          child: Text(
            computer.sshError.split('\n\n').first,
            style: type.caption.copyWith(color: palette.danger),
          ),
        ),
      if (joining) ...[
        const SizedBox(height: Space.s),
        Align(
          alignment: AlignmentDirectional.centerStart,
          child: Button(
            label: 'Show the command…',
            onPressed: () =>
                unawaited(showNewJoinCommand(context, computer!.id)),
          ),
        ),
      ],
      if (request.comment.isNotEmpty) ...[
        const SizedBox(height: Space.xs),
        Text(
          request.comment,
          style: type.body.copyWith(color: palette.textMuted),
        ),
      ],
    ];
  }
}

/// One fact of what approving a request does: "Goes to:
/// matt@build.example.com".
class RequestFact extends StatelessWidget {
  const RequestFact(this.label, this.value, {super.key, this.mono = false});

  final String label;
  final String value;

  /// In the code face: a value to compare character by character.
  final bool mono;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Padding(
      padding: const EdgeInsets.only(top: 2),
      child: Text.rich(
        TextSpan(
          children: [
            TextSpan(
              text: '$label: ',
              style: TextStyle(color: palette.textMuted),
            ),
            TextSpan(
              text: value,
              style: mono
                  ? TextStyles.code.copyWith(color: palette.text)
                  : null,
            ),
          ],
        ),
        style: type.body.copyWith(color: palette.text),
      ),
    );
  }
}

/// A part of the card's facts: "What goes with June:".
class _Heading extends StatelessWidget {
  const _Heading(this.text);

  final String text;

  @override
  Widget build(BuildContext context) => Text(
    text,
    style: TypeScale.of(context).caption.copyWith(
      color: Palette.of(context).textMuted,
      fontWeight: FontWeight.w500,
    ),
  );
}

/// Claktory's own warning, in the card's warning box.
class _WarningBox extends StatelessWidget {
  const _WarningBox(this.text);

  final String text;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Container(
      padding: const EdgeInsets.all(Space.s),
      decoration: BoxDecoration(
        color: palette.signal.withValues(alpha: 0.06),
        border: Border.all(color: palette.signal.withValues(alpha: 0.4)),
        borderRadius: BorderRadius.circular(Radii.control),
      ),
      child: Text(
        text,
        style: TypeScale.of(context).body.copyWith(color: palette.text),
      ),
    );
  }
}

/// A request's asker's reason, set apart as its words, never as
/// Claktory's.
class RequestReason extends StatelessWidget {
  const RequestReason({
    super.key,
    required this.askerName,
    required this.reason,
    required this.color,
  });

  final String askerName;
  final String reason;
  final Color color;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          "$askerName's reason",
          style: type.caption.copyWith(color: palette.textFaint),
        ),
        const SizedBox(height: 2),
        Container(
          padding: const EdgeInsets.only(left: Space.s),
          decoration: BoxDecoration(
            border: Border(
              left: BorderSide(color: color.withValues(alpha: 0.5), width: 2),
            ),
          ),
          child: ShowMore(
            child: Text(
              reason,
              style: type.body.copyWith(color: palette.textMuted),
            ),
          ),
        ),
      ],
    );
  }
}
