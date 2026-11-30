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
import 'devices.dart' show thisDeviceKind;
import 'dictation.dart' show cardWordsIn;
import 'extensions.dart' show logTime;
import 'identity.dart';
import 'mobile/metrics.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'selection.dart' show SelectableArea;
import 'usage.dart' show formatDollars;
import 'usage_resets.dart' show resetCount;
import 'visible_codes.dart' show nameInText, proseCodes;

/// What a provider request asks, in a line: "Sign in to OpenRouter?",
/// "Move June to Claude Opus 4.8, billed per use?".
String providerRequestSummary(ProviderRequest request) {
  final provider = nameInText(request.providerName);
  return switch (request.kind) {
    ProviderRequestKind.PROVIDER_REQUEST_KIND_USE_RESET =>
      'Use a usage reset on $provider?',
    ProviderRequestKind.PROVIDER_REQUEST_KIND_CONTINUE_METERED =>
      'Move ${nameInText(request.agentName)} to '
          '${nameInText(request.modelToName)}, billed per use?',
    ProviderRequestKind.PROVIDER_REQUEST_KIND_SIGN_IN =>
      request.addAccount
          ? 'Add an account to $provider?'
          : 'Sign in to $provider?',
    ProviderRequestKind.PROVIDER_REQUEST_KIND_RECONNECT =>
      'Sign in to $provider again?',
    ProviderRequestKind.PROVIDER_REQUEST_KIND_REMOVE =>
      'Remove ${nameInText(request.accountLabel)} from $provider?',
    _ => 'Change $provider?',
  };
}

/// What a model costs per million tokens: "\$3 per million tokens read,
/// \$15 per million written", or that it's unknown.
String providerPrice(ProviderRequest request) =>
    request.priceInput == 0 && request.priceOutput == 0
    ? 'Price unknown'
    : '${formatDollars(request.priceInput)} per million tokens read, '
          '${formatDollars(request.priceOutput)} per million written';

/// How a decided provider request ended, in its card's words.
String providerRequestOutcome(ProviderRequest request) =>
    switch (request.state) {
      ProviderRequestState.PROVIDER_REQUEST_STATE_APPROVED =>
        'Approved · under way',
      ProviderRequestState.PROVIDER_REQUEST_STATE_DONE =>
        request.outcome.isEmpty ? 'Done' : request.outcome,
      ProviderRequestState.PROVIDER_REQUEST_STATE_FAILED =>
        request.error.isEmpty
            ? "Approved, but it couldn't be done"
            : "Approved, but it couldn't be done: ${request.error}",
      ProviderRequestState.PROVIDER_REQUEST_STATE_REPLACED =>
        'Replaced by a newer request',
      _ when request.replied => 'Replied',
      _ => 'Declined',
    };

const _exactly = 'Approving allows exactly this, and nothing more.';

/// An admin agent's request about a model provider, in its conversation:
/// using a usage reset, moving an agent at its limit onto a model billed
/// per use, signing in (or again), or removing an account. What approving
/// does, fact by fact, the agent's reason set apart, and Decline or
/// Approve. A sign-in approved with no saved key runs here, on the device
/// that approved it, as Settings → Providers runs one.
class ProviderRequestCard extends StatefulWidget {
  const ProviderRequestCard(
    this.request, {
    super.key,
    required this.agentId,
    required this.seq,
  });

  final ProviderRequest request;

  /// Whose conversation shows it: the asker's.
  final String agentId;

  /// The entry's seq in that conversation.
  final int seq;

  @override
  State<ProviderRequestCard> createState() => _ProviderRequestCardState();
}

class _ProviderRequestCardState extends State<ProviderRequestCard>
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
      widget.request.state ==
      ProviderRequestState.PROVIDER_REQUEST_STATE_PENDING;

  /// [reply]: the comment goes to the agent as the person's reply, and
  /// nothing is done. [reason]: the no's, from focus mode's dock.
  Future<void> _decide({
    required bool approve,
    bool reply = false,
    String? reason,
    bool rethrowing = false,
  }) async {
    if (_deciding != null) return;
    final scope = AppScope.scope(context);
    if (!await cardWordsIn(this, _comment, rethrowing: rethrowing)) return;
    setState(() {
      _deciding = approve;
      _error = null;
    });
    try {
      final start = await scope.backend.decideProviderRequest(
        widget.agentId,
        widget.seq,
        approve: approve,
        digest: widget.request.digest,
        comment: noComment(reason, _comment.text),
        reply: reply,
      );
      if (start != null && mounted) {
        // The sign-in runs here, where it was approved: Settings →
        // Providers shows its code, page or key field.
        AppScope.openProviders(context);
        await scope.login.start(
          start.providerId,
          start.methodId,
          addAccount: start.addAccount,
        );
      }
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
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
        request.state == ProviderRequestState.PROVIDER_REQUEST_STATE_DECLINED ||
        request.state == ProviderRequestState.PROVIDER_REQUEST_STATE_REPLACED;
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
          providerRequestSummary(request),
          style: type.emphasis.copyWith(
            color: muted ? palette.textMuted : palette.text,
          ),
        ),
        const SizedBox(height: Space.s),
        ..._facts(palette, type),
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

  /// What approving does, kind by kind.
  List<Widget> _facts(Palette palette, TypeScale type) {
    final request = widget.request;
    final caption = type.caption.copyWith(color: palette.textMuted);
    final line = type.body.copyWith(color: palette.text);
    final account = nameInText(request.accountLabel);
    switch (request.kind) {
      case ProviderRequestKind.PROVIDER_REQUEST_KIND_USE_RESET:
        final reset = request.reset;
        return [
          if (account.isNotEmpty) RequestFact('Account', account),
          RequestFact('Reset', nameInText(reset.label)),
          if (reset.detail.isNotEmpty) Text(reset.detail, style: line),
          Text(resetCount(reset, DateTime.now()), style: caption),
          if (!reset.usable)
            Text(
              reset.unavailable.isEmpty
                  ? "${nameInText(request.providerName)} says this reset "
                        "can't be used now."
                  : reset.unavailable,
              style: caption,
            ),
        ];
      case ProviderRequestKind.PROVIDER_REQUEST_KIND_CONTINUE_METERED:
        final to = [
          nameInText(request.modelToName),
          if (request.modelTo.isNotEmpty &&
              request.modelTo != request.modelToName)
            '(${nameInText(request.modelTo)})',
        ].join(' ');
        return [
          RequestFact('Agent', nameInText(request.agentName)),
          if (request.modelFrom.isNotEmpty)
            RequestFact('From', nameInText(request.modelFrom)),
          RequestFact(
            'To',
            request.effortTo.isEmpty ? to : '$to, ${request.effortTo}',
          ),
          if (request.meteredAccounts.isNotEmpty)
            RequestFact(
              'Billed to',
              request.meteredAccounts.map(nameInText).join(', '),
            ),
          RequestFact('Price', providerPrice(request)),
          const SizedBox(height: Space.xs),
          Text(
            '${nameInText(request.agentName)} is waiting on a usage limit. '
            'Approving carries on now, billed per use, and goes back by '
            'itself once its own provider has room again.',
            style: caption,
          ),
        ];
      case ProviderRequestKind.PROVIDER_REQUEST_KIND_SIGN_IN ||
          ProviderRequestKind.PROVIDER_REQUEST_KIND_RECONNECT:
        final key = request.methodId == 'api_key';
        final reconnect =
            request.kind == ProviderRequestKind.PROVIDER_REQUEST_KIND_RECONNECT;
        return [
          RequestFact('Provider', nameInText(request.providerName)),
          RequestFact('With', key ? 'An API key' : 'Your subscription'),
          if (reconnect && account.isNotEmpty) RequestFact('Account', account),
          if (request.secretName.isNotEmpty)
            RequestFact(
              'Key',
              request.secretVariable.isEmpty
                  ? 'From your secrets: ${nameInText(request.secretName)}'
                  : 'From your secrets: ${nameInText(request.secretName)} '
                        '(${nameInText(request.secretVariable)})',
            ),
          const SizedBox(height: Space.xs),
          Text(
            request.secretName.isNotEmpty
                // Where its value goes and who holds it, in Claktory's
                // words.
                ? (request.secretNotice.isNotEmpty
                      ? request.secretNotice
                      : 'Claktory signs in with it.')
                : key
                ? 'Once you approve, you enter the key on this '
                      '$thisDeviceKind. No agent sees it.'
                : 'Once you approve, you sign in on this $thisDeviceKind.',
            style: caption,
          ),
          if (request.addAccount && !reconnect)
            Text(
              'It adds an account, keeping the ones signed in.',
              style: caption,
            ),
        ];
      case ProviderRequestKind.PROVIDER_REQUEST_KIND_REMOVE:
        return [
          RequestFact('Account', account),
          if (request.fallbacks.isNotEmpty) ...[
            const SizedBox(height: Space.s),
            Text(
              'Then',
              style: type.caption.copyWith(
                color: palette.textMuted,
                fontWeight: FontWeight.w500,
              ),
            ),
            for (final fallback in request.fallbacks)
              Padding(
                padding: const EdgeInsets.only(left: Space.xs, top: 2),
                child: Text('•  ${_fallbackLine(fallback)}', style: line),
              ),
          ],
        ];
      default:
        return const [];
    }
  }

  List<Widget> _pendingRow(Palette palette, TypeScale type, String askerName) {
    final busy = _deciding != null;
    final status = _error != null
        ? null
        : _deciding != null
        ? 'Sending…'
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

  List<Widget> _decided(Palette palette, TypeScale type, Color color) {
    final request = widget.request;
    final decided = request.decidedMs.toInt();
    final tone = switch (request.state) {
      ProviderRequestState.PROVIDER_REQUEST_STATE_APPROVED ||
      ProviderRequestState.PROVIDER_REQUEST_STATE_DONE => color,
      ProviderRequestState.PROVIDER_REQUEST_STATE_FAILED => palette.danger,
      _ => palette.textMuted,
    };
    final approved =
        request.state == ProviderRequestState.PROVIDER_REQUEST_STATE_APPROVED ||
        request.state == ProviderRequestState.PROVIDER_REQUEST_STATE_DONE ||
        request.state == ProviderRequestState.PROVIDER_REQUEST_STATE_FAILED;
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
                    text: providerRequestOutcome(request),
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

/// What an agent (or a number of chats) uses once the account is gone:
/// "June uses Claude Sonnet 5", "3 chats wait for a sign-in".
String _fallbackLine(ProviderFallback fallback) {
  final who = nameInText(fallback.agentName);
  // A number of chats, as Claktory counts them: "1 chat", "3 chats".
  final chats = fallback.agentId.isEmpty && !who.startsWith('1 ');
  if (fallback.fallsBackTo.isEmpty) {
    return chats ? '$who wait for a sign-in' : '$who waits for a sign-in';
  }
  return chats
      ? '$who use ${nameInText(fallback.fallsBackTo)}'
      : '$who uses ${nameInText(fallback.fallsBackTo)}';
}
