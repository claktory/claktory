import 'dart:async';

import 'package:flutter/widgets.dart';

import 'avatar.dart';
import 'backend.dart';
import 'card_answer.dart'
    show CardAnswer, PublishesAnswer, ReplyButton, noComment, wordsCantGoLine;
import 'characters/character.dart';
import 'computer_request_card.dart' show RequestFact, RequestReason;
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
import 'settings_view.dart' show versionLabel;
import 'update.dart'
    show UpdateRun, claktoryOn, claktoryRestartsText, isNewer, replacesItself;
import 'usage_wait.dart' show atWork;
import 'visible_codes.dart' show proseCodes;

/// What an update request asks, in a line: "Update Claktory to v0.1.33?".
String updateRequestSummary(UpdateRequest request) =>
    'Update Claktory to ${versionLabel(request.to)}?';

/// How a decided update request ended, in its card's words.
String updateRequestOutcome(UpdateRequest request) => switch (request.state) {
  UpdateRequestState.UPDATE_REQUEST_STATE_APPROVED =>
    request.appOnly ? 'Approved · updating the app' : 'Approved · updating',
  UpdateRequestState.UPDATE_REQUEST_STATE_INSTALLED =>
    'Updated to ${versionLabel(request.to)}',
  UpdateRequestState.UPDATE_REQUEST_STATE_FAILED =>
    request.error.isEmpty
        ? "Approved, but it couldn't be done"
        : "Approved, but it couldn't be done: ${request.error}",
  UpdateRequestState.UPDATE_REQUEST_STATE_REPLACED =>
    'Replaced by a newer request',
  _ when request.replied => 'Replied',
  _ => 'Declined',
};

const _exactly = 'Approving allows exactly this, and nothing more.';

/// An admin agent's request to update Claktory (updates_install), in its
/// conversation: what updates and what that does to the agents at work,
/// the agent's reason set apart, and Decline or Approve. Approving does
/// what Update does on this device: this Mac's app is replaced with it
/// when it's older, and an app on another machine fetches the release's
/// own and swaps itself, the request named in place of InstallUpdate.
class UpdateRequestCard extends StatefulWidget {
  const UpdateRequestCard(
    this.request, {
    super.key,
    required this.agentId,
    required this.seq,
  });

  final UpdateRequest request;

  /// Whose conversation shows it: the asker's.
  final String agentId;

  /// The entry's seq in that conversation.
  final int seq;

  @override
  State<UpdateRequestCard> createState() => _UpdateRequestCardState();
}

class _UpdateRequestCardState extends State<UpdateRequestCard>
    with PublishesAnswer {
  final _comment = TextEditingController();

  /// Which decision is on its way.
  bool? _deciding;
  String? _error;

  @override
  void dispose() {
    _comment.dispose();
    super.dispose();
  }

  bool get _pending =>
      widget.request.state == UpdateRequestState.UPDATE_REQUEST_STATE_PENDING;

  /// [reply]: the comment goes to the agent as the person's reply, and
  /// nothing is installed. [reason]: the no's, from focus mode's dock.
  Future<void> _decline({
    bool reply = false,
    String? reason,
    bool rethrowing = false,
  }) async {
    if (_deciding != null) return;
    final backend = AppScope.of(context);
    if (!await cardWordsIn(this, _comment, rethrowing: rethrowing)) return;
    setState(() {
      _deciding = false;
      _error = null;
    });
    try {
      await backend.decideUpdateRequest(
        widget.agentId,
        widget.seq,
        approve: false,
        comment: noComment(reason, _comment.text),
        reply: reply,
      );
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
      if (rethrowing) rethrow;
    } finally {
      if (mounted) setState(() => _deciding = null);
    }
  }

  /// Update, as the banner's: the request approved where it would send
  /// InstallUpdate. What went wrong is the update's own failure.
  Future<void> _approve({bool rethrowing = false}) async {
    if (_deciding != null) return;
    final scope = AppScope.scope(context);
    final run = UpdateRun.of(scope.backend);
    final request = widget.request;
    setState(() {
      _deciding = true;
      _error = null;
    });
    try {
      await run.update(
        scope,
        scope.backend.workspace.workspace,
        install: (appPath) => scope.backend.decideUpdateRequest(
          widget.agentId,
          widget.seq,
          approve: true,
          digest: request.digest,
          appPath: appPath,
        ),
      );
      final failure = run.failureDetail;
      if (failure != null) {
        if (mounted) setState(() => _error = failure);
        if (rethrowing) throw RequestFailure(failure);
      }
    } finally {
      if (mounted) setState(() => _deciding = null);
    }
  }

  void _submit() => unawaited(_decline(reply: true));

  @override
  CardAnswer? answerNow() {
    if (!_pending) return null;
    final busy = _deciding != null || _updateUnderWay;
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
      onReply: busy ? null : () => _decline(reply: true, rethrowing: true),
      busy: busy,
      error: _error,
      onYes: busy ? null : () => _approve(rethrowing: true),
      onSubmit: busy ? null : () => _decline(reply: true, rethrowing: true),
      onNo: busy
          ? null
          : (reason) => _decline(reason: reason, rethrowing: true),
    );
  }

  /// An update this app started elsewhere (the banner's Update) is under
  /// way: approving now would only join it.
  bool get _updateUnderWay =>
      _deciding == null && UpdateRun.of(AppScope.of(context)).updating;

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.scope(context);
    final store = scope.backend.workspace;
    return ListenableBuilder(
      listenable: Listenable.merge([
        store,
        _comment,
        UpdateRun.of(scope.backend),
      ]),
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
        request.state == UpdateRequestState.UPDATE_REQUEST_STATE_DECLINED ||
        request.state == UpdateRequestState.UPDATE_REQUEST_STATE_REPLACED;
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
          updateRequestSummary(request),
          style: type.emphasis.copyWith(
            color: muted ? palette.textMuted : palette.text,
          ),
        ),
        const SizedBox(height: Space.s),
        ..._facts(palette, type, workspace),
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

  /// What updates, and what it does: the Claktory restarting with the
  /// agents at work carrying on after, or only the app; this app closing
  /// and opening again when it's replaced too.
  List<Widget> _facts(Palette palette, TypeScale type, Workspace workspace) {
    final request = widget.request;
    final scope = AppScope.scope(context);
    final working = [
      for (final agent in workspace.agents)
        if (atWork(agent)) agent.name,
    ];
    final thisApp =
        request.app &&
        replacesItself &&
        isNewer(request.to, scope.appBuild.version);
    return [
      RequestFact('From', versionLabel(request.from)),
      RequestFact('To', versionLabel(request.to)),
      const SizedBox(height: Space.s),
      if (request.appOnly)
        Text(
          "Only the app updates. Claktory doesn't restart, and agents keep "
          'working.',
          style: type.body.copyWith(color: palette.text),
        )
      else
        RequestFact(claktoryOn(scope.backend), claktoryRestartsText(working)),
      if (thisApp) RequestFact('This app', 'Closes and opens again by itself.'),
    ];
  }

  List<Widget> _pendingRow(Palette palette, TypeScale type, String askerName) {
    final busy = _deciding != null;
    final underWay = _updateUnderWay;
    final progress = UpdateRun.of(AppScope.of(context)).progress;
    final status = _error != null
        ? null
        : _deciding == true
        ? (progress == null || progress.size <= 0
              ? 'Updating…'
              : 'Downloading the app… ${(progress.fraction * 100).round()}%')
        : _deciding == false
        ? 'Sending…'
        : underWay
        ? 'An update is under way already.'
        : null;
    if (bareInDock) {
      return [
        Text(
          _error ?? status ?? _exactly,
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
                  status ??
                  (typed ? wordsCantGoLine('Approve') : _exactly),
              color: _error == null ? null : palette.danger,
            ),
            quiet: [
              Button(
                label: 'Decline',
                filled: true,
                onPressed: busy ? null : () => _decline(),
              ),
            ],
            primary: Button(
              label: 'Approve',
              primary: true,
              onPressed: busy || typed || underWay ? null : () => _approve(),
            ),
          ),
        ),
      ),
    ];
  }

  List<Widget> _decided(Palette palette, TypeScale type, Color color) {
    final request = widget.request;
    final decided = request.decidedMs.toInt();
    final tone = switch (request.state) {
      UpdateRequestState.UPDATE_REQUEST_STATE_APPROVED ||
      UpdateRequestState.UPDATE_REQUEST_STATE_INSTALLED => color,
      UpdateRequestState.UPDATE_REQUEST_STATE_FAILED => palette.danger,
      _ => palette.textMuted,
    };
    final approved =
        request.state == UpdateRequestState.UPDATE_REQUEST_STATE_APPROVED ||
        request.state == UpdateRequestState.UPDATE_REQUEST_STATE_INSTALLED;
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
                    text: updateRequestOutcome(request),
                    style: TextStyle(color: tone, fontWeight: FontWeight.w500),
                  ),
                  if (approved && request.device.isNotEmpty)
                    TextSpan(
                      text: ' · on ${request.device}',
                      style: TextStyle(color: palette.textFaint),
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
    ];
  }
}
