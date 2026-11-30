// An admin agent's request to create an organization (its org_create
// tool): one card, bound by its digest, with the organization read from
// the starter file, the server it goes on, what starts there, then each
// step as it happens, Join at the end, or what failed.
import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import '../attachments.dart' show pickFiles;
import '../avatar.dart';
import '../backend.dart';
import '../card_answer.dart'
    show CardAnswer, PublishesAnswer, ReplyButton, noComment, wordsCantGoLine;
import '../characters/character.dart';
import '../claktory_problem.dart' show showAddClaktory;
import '../command_card.dart' show CommandBlock;
import '../computer_request_card.dart'
    show
        RequestFact,
        RequestReason,
        computerRequestDestination,
        computerRequestSignIn;
import '../controls.dart';
import '../decision.dart'
    show CardAnswerBlock, CardLine, CardRow, CommentTyped, DecisionComment;
import '../dictation.dart' show cardWordsIn;
import '../extensions.dart' show StatusMark, logTime;
import '../identity.dart';
import '../mobile/metrics.dart';
import '../protocol/factory/v1/factory.pb.dart';
import '../scope.dart';
import '../selection.dart' show SelectableArea;
import '../visible_codes.dart' show nameInText, proseCodes;

/// What an organization request asks, in a line: "Set up Acme on box-1?".
String orgCreateSummary(OrgCreateRequest request) {
  final org = request.orgName.isEmpty
      ? 'an organization'
      : nameInText(request.orgName);
  final servers = [
    for (final server in request.servers) nameInText(server.target),
  ];
  return servers.isEmpty
      ? 'Set up $org?'
      : 'Set up $org on ${_andList(servers)}?';
}

/// The organization's other hosts, after its address: its relays, where
/// it's looked up and its door, each once.
List<String> _alsoUses(OrgCreateRequest request) => {
  ...request.relayHosts,
  request.lookupHost,
  request.doorHost,
}.where((host) => host.isNotEmpty && host != request.linkHost).toList();

/// "A", "A and B", "A, B and C".
String _andList(List<String> items) => items.length < 2
    ? items.join()
    : '${items.take(items.length - 1).join(', ')} and ${items.last}';

/// The folder a path is in, as people name it: "Downloads" for
/// "~/Downloads/acme-starter.json".
String _folderOf(String path) {
  final parts = path.split('/').where((part) => part.isNotEmpty).toList();
  return parts.length < 2 ? path : parts[parts.length - 2];
}

/// "anyone with an acme.com Google account", and the emails let in.
String orgCreateWhoJoins(OrgCreateRequest request) {
  final domains = request.admissionDomains;
  final emails = request.admissionEmails;
  final anyone = domains.isEmpty
      ? ''
      : 'anyone with ${domains.length == 1 ? 'an' : 'a'} '
            '${_orList(domains)} Google account';
  return switch ((anyone.isEmpty, emails.isEmpty)) {
    (true, true) => 'only people an admin lets in',
    (false, true) => anyone,
    (true, false) => _andList(emails),
    (false, false) => '$anyone, and ${_andList(emails)}',
  };
}

String _orList(List<String> items) => items.length < 2
    ? items.join()
    : '${items.take(items.length - 1).join(', ')} or ${items.last}';

/// Asks for a starter file on this device: its contents and name, or null
/// when none was chosen. Tests replace it.
Future<({List<int> bytes, String name})?> Function() pickStarterFile =
    _pickStarterFile;

Future<({List<int> bytes, String name})?> _pickStarterFile() async {
  final paths = await pickFiles();
  if (paths.isEmpty) return null;
  final file = File(paths.first);
  return (bytes: await file.readAsBytes(), name: file.uri.pathSegments.last);
}

/// An admin agent's request to create an organization, shown exactly as
/// approving it would do it: the organization from its starter file, the
/// server and what starts there, the agent's reason set apart, then
/// Decline or Approve. Approved, the same card shows each step, Join at
/// the end, or what failed.
class OrgCreateCard extends StatefulWidget {
  const OrgCreateCard(
    this.request, {
    super.key,
    required this.agentId,
    required this.seq,
  });

  final OrgCreateRequest request;

  /// Whose conversation shows it: the asker's.
  final String agentId;

  /// The entry's seq in that conversation.
  final int seq;

  @override
  State<OrgCreateCard> createState() => _OrgCreateCardState();
}

class _OrgCreateCardState extends State<OrgCreateCard> with PublishesAnswer {
  final _comment = TextEditingController();

  /// The first admin's email, when the starter file names none.
  final _admin = TextEditingController();

  /// Which decision is on its way.
  DecideOrgCreateAction? _deciding;
  String? _error;

  @override
  void dispose() {
    _comment.dispose();
    _admin.dispose();
    super.dispose();
  }

  OrgCreateRequest get _request => widget.request;

  bool get _pending =>
      _request.state == OrgCreateState.ORG_CREATE_STATE_PENDING;

  bool get _needsAdmin => _request.firstAdmin.isEmpty;

  /// Why Approve is off, when it is: no starter file, or no first admin.
  String? get _cantApprove {
    if (_request.starterMissing) return 'Choose the starter file first.';
    if (_needsAdmin && !_admin.text.contains('@')) {
      return "Enter the first admin's email.";
    }
    return null;
  }

  Future<void> _decide(
    DecideOrgCreateAction action, {
    String? reason,
    bool rethrowing = false,
    List<int> starter = const [],
    String starterName = '',
  }) async {
    if (_deciding != null) return;
    final backend = AppScope.of(context);
    final words =
        action !=
            DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_CHOOSE_STARTER &&
        action != DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_CHECK_AGAIN;
    if (words && !await cardWordsIn(this, _comment, rethrowing: rethrowing)) {
      return;
    }
    setState(() {
      _deciding = action;
      _error = null;
    });
    try {
      await backend.decideOrgCreate(
        widget.agentId,
        widget.seq,
        action,
        digest: action == DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_APPROVE
            ? _request.digest
            : '',
        comment: words ? noComment(reason, _comment.text) : '',
        firstAdmin:
            action == DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_APPROVE &&
                _needsAdmin
            ? _admin.text.trim()
            : '',
        starter: starter,
        starterName: starterName,
      );
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
      if (rethrowing) rethrow;
    } finally {
      if (mounted) setState(() => _deciding = null);
    }
  }

  void _approve() => unawaited(
    _decide(DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_APPROVE),
  );

  void _submit() =>
      unawaited(_decide(DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_REPLY));

  /// Choose another file… or Choose the starter file…: its contents go to
  /// Claktory, which redraws the card from it to approve.
  Future<void> _chooseStarter() async {
    final chosen = await pickStarterFile();
    if (chosen == null || !mounted) return;
    await _decide(
      DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_CHOOSE_STARTER,
      starter: chosen.bytes,
      starterName: chosen.name,
    );
  }

  @override
  CardAnswer? answerNow() {
    if (!_pending) return null;
    final busy = _deciding != null;
    final docked = bareInDock;
    final cant = _cantApprove;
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
          : () => _decide(
              DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_REPLY,
              rethrowing: true,
            ),
      busy: busy,
      error: _error ?? cant,
      onYes: busy || cant != null
          ? null
          : () => _decide(
              DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_APPROVE,
              rethrowing: true,
            ),
      onSubmit: busy
          ? null
          : () => _decide(
              DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_REPLY,
              rethrowing: true,
            ),
      onNo: busy
          ? null
          : (reason) => _decide(
              DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_DECLINE,
              reason: reason,
              rethrowing: true,
            ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final store = AppScope.of(context).workspace;
    return ListenableBuilder(
      listenable: Listenable.merge([store, _comment, _admin]),
      builder: (context, _) {
        publishAnswer();
        return _card(context, store.workspace);
      },
    );
  }

  Widget _card(BuildContext context, Workspace workspace) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final request = _request;
    final asker =
        workspace.agents.where((a) => a.id == request.askerId).firstOrNull ??
        workspace.agents.where((a) => a.id == widget.agentId).firstOrNull;
    final color = agentColor(asker?.color ?? 'blue');
    final askerName = asker?.name ?? 'The agent';
    final pending = _pending;
    final muted =
        request.state == OrgCreateState.ORG_CREATE_STATE_DECLINED ||
        request.state == OrgCreateState.ORG_CREATE_STATE_REPLACED;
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
          orgCreateSummary(request),
          style: type.emphasis.copyWith(
            color: muted ? palette.textMuted : palette.text,
          ),
        ),
        const SizedBox(height: Space.s),
        ..._organization(palette, type, pending),
        for (final server in request.servers) ...[
          const SizedBox(height: Space.m),
          ..._server(palette, type, server),
        ],
        const SizedBox(height: Space.m),
        ..._starts(palette, type),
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
          ..._decided(palette, type, color),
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

  /// The organization, from its starter file: where the file is, the
  /// organization's addresses, who joins first and who can join, and what
  /// approving does with the file.
  List<Widget> _organization(Palette palette, TypeScale type, bool pending) {
    final request = _request;
    final caption = type.caption.copyWith(color: palette.textMuted);
    final machine = nameInText(request.starterMachine);
    final folder = _folderOf(request.starterPath);
    final busy = _deciding != null;
    final choose = pending
        ? Padding(
            padding: const EdgeInsets.only(top: Space.s),
            child: Align(
              alignment: AlignmentDirectional.centerStart,
              child: Button(
                label: request.starterMissing
                    ? 'Choose the starter file…'
                    : 'Choose another file…',
                onPressed: busy ? null : () => unawaited(_chooseStarter()),
              ),
            ),
          )
        : null;
    if (request.starterMissing) {
      return [
        Text(
          request.starterPath.isEmpty
              ? 'No starter file yet.'
              : 'No starter file at ${request.starterPath} on $machine.',
          style: type.body.copyWith(color: palette.text),
        ),
        ?choose,
      ];
    }
    final org = nameInText(request.orgName);
    return [
      _Heading('$org, from ${request.starterFileName}'),
      if (!request.starterFromDevice && request.starterPath.isNotEmpty)
        RequestFact('Where', '$folder on $machine'),
      RequestFact('Address', request.linkHost),
      if (_alsoUses(request) case final hosts when hosts.isNotEmpty)
        RequestFact('Also uses', hosts.join(', ')),
      if (!_needsAdmin)
        RequestFact('Joins first', request.firstAdmin)
      else if (pending) ...[
        const SizedBox(height: Space.s),
        Text("The starter file doesn't say who joins first.", style: caption),
        const SizedBox(height: Space.xs),
        TextField(
          controller: _admin,
          placeholder: 'Email of the first admin',
          keyboardType: TextInputType.emailAddress,
          autocorrect: false,
        ),
      ],
      RequestFact('Who can join', orgCreateWhoJoins(request)),
      if (pending) ...[
        const SizedBox(height: Space.s),
        Text(
          request.starterFromDevice
              ? 'Approving sends the starter file to Claktory on $machine.'
              : 'Approving keeps the starter file with Claktory’s secrets on '
                    '$machine and deletes it from $folder there.',
          style: caption,
        ),
        ?choose,
      ],
    ];
  }

  /// A server, with computers_add's rows: as asked, where ssh goes, the
  /// keys it signs in with and the host's key.
  List<Widget> _server(
    Palette palette,
    TypeScale type,
    OrgCreateServer server,
  ) {
    final ssh = ComputerRequest(
      sshHost: server.sshHost,
      sshUser: server.sshUser,
      sshPort: server.sshPort,
      sshProxy: server.sshProxy,
      sshIdentities: server.sshIdentities,
      sshAgent: server.sshAgent,
    );
    final signIn = computerRequestSignIn(ssh);
    final known = server.hostKey == ComputerHostKey.COMPUTER_HOST_KEY_KNOWN;
    return [
      _Heading(nameInText(server.target)),
      RequestFact('Asked for', server.target),
      RequestFact('Goes to', computerRequestDestination(ssh)),
      if (signIn.isNotEmpty)
        RequestFact(
          server.sshIdentities.isEmpty
              ? 'Signs in with'
              : 'Signs in with your ssh keys',
          signIn,
        ),
      if (server.hostKeyFingerprint.isNotEmpty) ...[
        RequestFact(
          'Host key',
          '${_keyType(server.hostKeyType)} ${server.hostKeyFingerprint}',
          mono: true,
        ),
        Padding(
          padding: const EdgeInsets.only(top: 2),
          child: Text(
            known
                ? "You've connected to it before."
                : 'New: approving trusts this key for ${server.sshHost}.',
            style: type.caption.copyWith(color: palette.textMuted),
          ),
        ),
      ],
    ];
  }

  /// What starts where, and who it's installed as.
  List<Widget> _starts(Palette palette, TypeScale type) {
    final request = _request;
    final org = request.orgName.isEmpty
        ? 'The organization'
        : nameInText(request.orgName);
    final servers = [
      for (final server in request.servers) nameInText(server.target),
    ];
    final first = nameInText(request.orgServer);
    final machine = nameInText(request.starterMachine);
    final users = {
      for (final server in request.servers)
        if (server.sshUser.isNotEmpty) server.sshUser,
    };
    final line = type.body.copyWith(color: palette.text);
    final caption = type.caption.copyWith(color: palette.textMuted);
    final one = servers.length == 1;
    return [
      _Heading('What starts'),
      RequestFact(first, "$org's Claktory (${_size(request.orgSize)})"),
      Padding(
        padding: const EdgeInsets.only(top: 2),
        child: Text(
          "Then $org's Claktory takes over ${_andList(servers)} from "
          '$machine.',
          style: line,
        ),
      ),
      const SizedBox(height: Space.s),
      Text(
        [
          users.length == 1
              ? 'Joining installs Claktory on ${one ? 'the server' : 'each '
                          'server'} as ${users.single} (never as root).'
              : 'Joining installs Claktory on ${one ? 'the server' : 'each '
                          'server'} (never as root).',
          one
              ? "The server runs $org's Claktory, not agents."
              : "The servers run $org's Claktories, not agents.",
        ].join(' '),
        style: caption,
      ),
    ];
  }

  List<Widget> _pendingRow(Palette palette, TypeScale type, String askerName) {
    final busy = _deciding != null;
    final cant = _cantApprove;
    const exactly = 'Approving allows exactly this, and nothing more.';
    if (bareInDock) {
      return [
        Text(
          _error ?? cant ?? exactly,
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
                  (busy
                      ? 'Sending…'
                      : typed
                      ? wordsCantGoLine('Approve')
                      : cant ?? exactly),
              color: _error == null ? null : palette.danger,
            ),
            quiet: [
              Button(
                label: 'Decline',
                filled: true,
                onPressed: busy
                    ? null
                    : () => unawaited(
                        _decide(
                          DecideOrgCreateAction
                              .DECIDE_ORG_CREATE_ACTION_DECLINE,
                        ),
                      ),
              ),
            ],
            primary: Button(
              label: 'Approve',
              primary: true,
              onPressed: busy || typed || cant != null ? null : _approve,
            ),
          ),
        ),
      ),
    ];
  }

  /// Decided: how it goes now (each step), Join once it's ready, what
  /// failed, or that it was declined, replied to or replaced.
  List<Widget> _decided(Palette palette, TypeScale type, Color color) {
    final request = _request;
    final caption = type.caption.copyWith(color: palette.textMuted);
    if (request.state == OrgCreateState.ORG_CREATE_STATE_REPLACED) {
      return [Text('Replaced by a newer request', style: caption)];
    }
    final declined = request.state == OrgCreateState.ORG_CREATE_STATE_DECLINED;
    final failed = request.state == OrgCreateState.ORG_CREATE_STATE_FAILED;
    final done = request.state == OrgCreateState.ORG_CREATE_STATE_DONE;
    final decided = request.decidedMs.toInt();
    final (String said, Color tone) = declined
        ? (request.replied ? 'Replied' : 'Declined', palette.textMuted)
        : (failed ? "Approved, but it couldn't be done" : 'Approved', color);
    final org = request.orgName.isEmpty
        ? 'The organization'
        : nameInText(request.orgName);
    final machine = nameInText(request.starterMachine);
    final underWay = request.state == OrgCreateState.ORG_CREATE_STATE_APPROVED;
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
                    style: TextStyle(
                      color: failed ? palette.danger : tone,
                      fontWeight: FontWeight.w500,
                    ),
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
      if (request.comment.isNotEmpty) ...[
        const SizedBox(height: Space.xs),
        Text(
          request.comment,
          style: type.body.copyWith(color: palette.textMuted),
        ),
      ],
      if (!declined) ...[
        if (request.steps.isNotEmpty) const SizedBox(height: Space.s),
        for (final step in request.steps) _StepLine(step, words: _stepWords),
        for (final server in request.servers)
          if (server.rehomeError.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(top: Space.xs),
              child: Text(
                '${nameInText(server.target)} stays with $machine: '
                '${server.rehomeError}',
                style: type.caption.copyWith(color: palette.danger),
              ),
            ),
        if (request.starterDeleted)
          Padding(
            padding: const EdgeInsets.only(top: Space.xs),
            child: Text(
              'The starter file is kept with Claktory’s secrets on $machine, '
              'and was deleted from ${_folderOf(request.starterPath)}.',
              style: caption,
            ),
          ),
        if (request.starterLeft)
          Padding(
            padding: const EdgeInsets.only(top: Space.xs),
            child: Text(
              "The file at ${request.starterPath} wasn't used and is still "
              'there.',
              style: caption,
            ),
          ),
        if (underWay) ...[
          const SizedBox(height: Space.s),
          Text(
            // An iPhone's, iPad's or Android's app is left, at any width;
            // a computer's window is closed.
            switch (defaultTargetPlatform) {
              TargetPlatform.iOS || TargetPlatform.android =>
                'You can leave Claktory. Setup carries on.',
              _ => 'You can close this window. Setup carries on.',
            },
            style: caption,
          ),
        ],
        if (done) ...[
          const SizedBox(height: Space.m),
          Text(
            '$org is ready',
            style: type.emphasis.copyWith(color: palette.text),
          ),
          const SizedBox(height: Space.xs),
          Text(
            request.firstAdmin.isEmpty
                ? 'Join it first, as its admin. Then invite your people.'
                : 'Join it first, as its admin, with ${request.firstAdmin}. '
                      'Then invite your people.',
            style: type.body.copyWith(color: palette.textMuted),
          ),
          if (Uri.tryParse(request.joinLink) case final link?
              when request.joinLink.isNotEmpty) ...[
            const SizedBox(height: Space.s),
            Align(
              alignment: AlignmentDirectional.centerEnd,
              child: Button(
                label: 'Join $org',
                primary: true,
                onPressed: () => showAddClaktory(context, join: link),
              ),
            ),
          ],
        ],
        if (failed) ..._failure(palette, type, org),
      ],
    ];
  }

  /// What failed, in its own words, with what to do about it.
  List<Widget> _failure(Palette palette, TypeScale type, String org) {
    final request = _request;
    final body = type.body.copyWith(color: palette.text);
    final danger = type.body.copyWith(color: palette.danger);
    final servers = [
      for (final server in request.servers) nameInText(server.target),
    ];
    final address = request.linkHost.isEmpty
        ? "$org's address"
        : request.linkHost;
    Widget said(String text, {bool loud = false}) => Padding(
      padding: const EdgeInsets.only(top: Space.s),
      child: Text(text, style: loud ? danger : body),
    );
    // What failed can be tried again (CHECK_AGAIN): [label] says what.
    List<Widget> again(String label) => [
      const SizedBox(height: Space.s),
      Align(
        alignment: AlignmentDirectional.centerEnd,
        child: Button(
          label: label,
          primary: true,
          onPressed: _deciding != null
              ? null
              : () => unawaited(
                  _decide(
                    DecideOrgCreateAction.DECIDE_ORG_CREATE_ACTION_CHECK_AGAIN,
                  ),
                ),
        ),
      ),
      if (_error case final error?) said(error, loud: true),
    ];
    return switch (request.failure) {
      OrgCreateFailure.ORG_CREATE_FAILURE_SSH => [
        said(
          request.error.isEmpty
              ? 'Nothing was installed. ssh couldn’t sign in to '
                    '${_andList(servers)} with your keys.'
              : 'Nothing was installed. ssh couldn’t sign in to '
                    '${_andList(servers)} with your keys: ${request.error}',
          loud: true,
        ),
      ],
      OrgCreateFailure.ORG_CREATE_FAILURE_NO_RUNTIME => [
        for (final server in request.servers)
          if (server.noRuntime) ...[
            said(
              '${nameInText(server.target)} needs Podman or Docker to run '
              "$org's Claktory. Run this in a terminal on "
              '${nameInText(request.starterMachine)}. It installs one on '
              '${nameInText(server.target)}, and may ask for '
              "${nameInText(server.target)}'s administrator password. Then "
              'check again.',
            ),
            if (server.installCommand.isNotEmpty) ...[
              const SizedBox(height: Space.xs),
              CommandBlock(server.installCommand, label: 'Copy command'),
            ],
          ],
        ...again('Check again'),
      ],
      OrgCreateFailure.ORG_CREATE_FAILURE_CLAIMED => [
        Padding(
          padding: const EdgeInsets.only(top: Space.s),
          child: Text(
            '$address is already taken by another Claktory',
            style: type.emphasis.copyWith(color: palette.danger),
          ),
        ),
        said(
          'This setup stopped. Don’t invite anyone yet. If you didn’t set up '
          '$org before, contact whoever provides $org’s address.',
        ),
      ],
      OrgCreateFailure.ORG_CREATE_FAILURE_CLAIM_EXPIRED => [
        Padding(
          padding: const EdgeInsets.only(top: Space.s),
          child: Text(
            'This starter file has expired',
            style: type.emphasis.copyWith(color: palette.text),
          ),
        ),
        said(
          'Get a new one from whoever provides $org’s address, then ask '
          '${_askerName()} again.',
        ),
      ],
      OrgCreateFailure.ORG_CREATE_FAILURE_STARTER_CHANGED => [
        said(
          'The starter file changed since you read it, so nothing was done.',
        ),
      ],
      OrgCreateFailure.ORG_CREATE_FAILURE_IMPORT_FAILED => [
        said(
          'The starter file was kept: Claktory couldn’t store it, so nothing '
          'was done.',
        ),
      ],
      _ => [
        if (request.error.isNotEmpty) said(request.error, loud: true),
        if (handOverFailed(request)) ...again('Try the hand-over again'),
      ],
    };
  }

  String _askerName() {
    final workspace = AppScope.of(context).workspace.workspace;
    return workspace.agents
            .where((a) => a.id == _request.askerId)
            .firstOrNull
            ?.name ??
        'the agent';
  }

  /// A step's words: doing ("Checking box-1…") and done ("box-1 is
  /// ready").
  (String doing, String done) _stepWords(OrgCreateStepKind kind) {
    final request = _request;
    final org = request.orgName.isEmpty
        ? 'The organization'
        : nameInText(request.orgName);
    final servers = _andList([
      for (final server in request.servers) nameInText(server.target),
    ]);
    final first = nameInText(request.orgServer);
    final address = request.linkHost;
    final many = request.servers.length > 1;
    return switch (kind) {
      OrgCreateStepKind.ORG_CREATE_STEP_KIND_CHECK => (
        'Checking $servers…',
        many ? '$servers are ready' : '$servers is ready',
      ),
      OrgCreateStepKind.ORG_CREATE_STEP_KIND_START => (
        "Starting $org's Claktory on $first…",
        "$org's Claktory started on $first",
      ),
      OrgCreateStepKind.ORG_CREATE_STEP_KIND_CONNECT => (
        'Connecting $address…',
        '$address now opens $org',
      ),
      OrgCreateStepKind.ORG_CREATE_STEP_KIND_HAND_OVER => (
        "Handing $servers to $org's Claktory…",
        "$org's Claktory took over $servers",
      ),
      _ => ('', ''),
    };
  }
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

/// The size of an organization's Claktory as the card says it:
/// "standard" is "Standard".
String _size(String size) =>
    size.isEmpty ? 'Standard' : '${size[0].toUpperCase()}${size.substring(1)}';

/// A part of the card's facts: "Acme, from acme-starter.json".
class _Heading extends StatelessWidget {
  const _Heading(this.text);

  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 2),
    child: Text(
      text,
      style: TypeScale.of(context).caption.copyWith(
        color: Palette.of(context).textMuted,
        fontWeight: FontWeight.w500,
      ),
    ),
  );
}

/// One step after Approve: "Checking box-1…" while it runs, "box-1 is
/// ready" once done, faint until it starts, in danger when it failed; its
/// mark drawn, as the checklist's are, in a slot of its own so the words
/// line up.
class _StepLine extends StatelessWidget {
  const _StepLine(this.step, {required this.words});

  final OrgCreateStep step;
  final (String, String) Function(OrgCreateStepKind kind) words;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final (doing, done) = words(step.kind);
    if (doing.isEmpty) return const SizedBox.shrink();
    final (String text, Color color, Widget mark) = switch (step.state) {
      OrgCreateStepState.ORG_CREATE_STEP_STATE_DONE => (
        done,
        palette.text,
        const StatusMark(status: ChecklistStatus.CHECKLIST_STATUS_DONE),
      ),
      OrgCreateStepState.ORG_CREATE_STEP_STATE_FAILED => (
        doing.replaceAll('…', ''),
        palette.danger,
        Semantics(
          label: 'Failed',
          child: ExtensionGlyph(
            icon: 'x',
            name: 'Failed',
            color: palette.danger,
            size: 14,
          ),
        ),
      ),
      OrgCreateStepState.ORG_CREATE_STEP_STATE_DOING => (
        doing,
        palette.text,
        const StatusMark(status: ChecklistStatus.CHECKLIST_STATUS_IN_PROGRESS),
      ),
      _ => (
        doing.replaceAll('…', ''),
        palette.textFaint,
        const StatusMark(status: ChecklistStatus.CHECKLIST_STATUS_OPEN),
      ),
    };
    final size = 14 * glyphGrowth(context, size: 14);
    return Padding(
      padding: const EdgeInsets.only(top: 2),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // As tall as the words' first line, the mark in its middle.
          SizedBox(
            width: size + Space.s,
            height:
                MediaQuery.textScalerOf(context)
                    .scale(type.body.fontSize ?? 14) *
                (type.body.height ?? 1.4),
            child: Align(
              alignment: AlignmentDirectional.centerStart,
              child: SizedBox.square(
                dimension: size,
                child: FittedBox(child: mark),
              ),
            ),
          ),
          Expanded(
            child: Text(text, style: type.body.copyWith(color: color)),
          ),
        ],
      ),
    );
  }
}

/// [request] failed only at handing its servers over, once its
/// organization's Claktory answered: that last step can be tried again.
bool handOverFailed(OrgCreateRequest request) {
  OrgCreateStepState? state(OrgCreateStepKind kind) =>
      request.steps.where((step) => step.kind == kind).firstOrNull?.state;
  return request.failure == OrgCreateFailure.ORG_CREATE_FAILURE_OTHER &&
      state(OrgCreateStepKind.ORG_CREATE_STEP_KIND_CONNECT) ==
          OrgCreateStepState.ORG_CREATE_STEP_STATE_DONE &&
      state(OrgCreateStepKind.ORG_CREATE_STEP_KIND_HAND_OVER) ==
          OrgCreateStepState.ORG_CREATE_STEP_STATE_FAILED;
}
