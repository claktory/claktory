// Needs you's item for the agents and chats waiting on one
// provider's usage limit or credit (Workspace.provider_waits), opened: the
// ways forward, all from the waiters themselves. Continue on another
// provider (for all of them, the count asked first), a usage reset the
// provider's accounts have, Try now, or Sign in… to another provider when
// there's none to carry on with.
import 'dart:async';

import 'package:flutter/widgets.dart';

import 'backend.dart' show RequestFailure, fireAndLog;
import 'card_answer.dart'
    show AnswerNotSent, CardAction, CardAnswer, PublishesAnswer;
import 'controls.dart';
import 'identity.dart';
import 'decision.dart' show CardLine, CardRow;
import 'mobile/needs_you_phone.dart' show phoneThumbRow;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'usage.dart';
import 'usage_resets.dart';
import 'usage_wait.dart';

/// [workspace]'s wait on [providerId], while there is one.
ProviderWait? providerWaitOf(Workspace workspace, String providerId) => [
  for (final wait in workspace.providerWaits)
    if (wait.providerId == providerId) wait,
].firstOrNull;

/// Who waits first: an agent, else a chat; the one the ways forward are
/// read from and sent with.
String firstWaiter(ProviderWait wait) =>
    wait.agentIds.firstOrNull ?? wait.chatIds.firstOrNull ?? '';

/// [wait]'s provider's accounts' circles, for its glyph and its resets.
List<UsageMeter> providerWaitMeters(Workspace workspace, ProviderWait wait) => [
  for (final meter in usageMeters(workspace.providers))
    if (meter.provider.id == wait.providerId) meter,
];

/// The opened item: what carrying on elsewhere would change, and the ways
/// forward.
class ProviderWaitCard extends StatefulWidget {
  const ProviderWaitCard({super.key, required this.wait});

  final ProviderWait wait;

  @override
  State<ProviderWaitCard> createState() => _ProviderWaitCardState();
}

class _ProviderWaitCardState extends State<ProviderWaitCard>
    with PublishesAnswer {
  var _busy = false;
  String? _error;

  /// [rethrowing] for focus mode's keys: refused, it throws, and
  /// cancelled it throws [AnswerNotSent].
  Future<void> _continue(
    String waiting,
    UsageWaitOptions options, {
    bool rethrowing = false,
  }) async {
    setState(() => _error = null);
    var sent = false;
    final refused = await continueOnAlternative(
      context,
      waiting: waiting,
      options: options,
      allOnly: true,
      // Busy once it's asked for, not while the person chooses.
      onSending: () {
        sent = true;
        if (mounted) setState(() => _busy = true);
      },
    );
    if (mounted) {
      setState(() {
        _busy = false;
        _error = refused;
      });
    }
    if (!rethrowing) return;
    if (refused != null) throw RequestFailure(refused);
    if (!sent) throw const AnswerNotSent();
  }

  /// The resets [wait]'s provider's accounts have left to use.
  List<WaitReset> _resets() => [
    for (final meter in providerWaitMeters(
      AppScope.of(context).workspace.workspace,
      widget.wait,
    ))
      for (final reset in resetsLeft(meter))
        if (reset.usable) (meter: meter, reset: reset),
  ];

  String _useLabel(WaitReset use) => 'Use ${inSentence(use.reset.label)}…';

  Future<void> _useReset(WaitReset use) =>
      useResetDialog(context, meter: use.meter, reset: use.reset);

  @override
  CardAnswer? answerNow() {
    final waiting = firstWaiter(widget.wait);
    final options = usageWaitOptions(context, waiting);
    final alternative = options?.alternative;
    // The yes: carrying on elsewhere; with nowhere else to go, the reset.
    final reset = alternative == null ? _resets().firstOrNull : null;
    if (alternative == null && reset == null) return null;
    return CardAnswer(
      key: 'usage:${widget.wait.providerId}',
      docked: false,
      // On a phone's or focus mode's foot: Try now, then the yes; the other
      // ways stay in the card.
      rowDocked: bareInDock,
      leading: waiting.isEmpty
          ? null
          : CardAction(
              'Try now',
              () => fireAndLog(AppScope.of(context).tryAgainNow(waiting)),
            ),
      yes: alternative != null
          ? 'Continue on ${alternative.providerName}'
          : _useLabel(reset!),
      no: '',
      busy: _busy,
      error: _error,
      onYes: _busy
          ? null
          : alternative != null
          ? () => _continue(waiting, options!, rethrowing: true)
          : () async {
              await _useReset(reset!);
              // Used, the wait ends and the item goes by itself.
              throw const AnswerNotSent();
            },
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final wait = widget.wait;
    final waiting = firstWaiter(wait);
    final options = usageWaitOptions(context, waiting);
    final alternative = options?.alternative;
    final count = wait.agentIds.length + wait.chatIds.length;
    // What carrying on would change is the first waiter's: said only when
    // it's the one waiting.
    final detail = options == null
        ? null
        : alternative != null && count > 1
        ? null
        : usageWaitDetail(options);
    publishAnswer();
    final resets = _resets();
    Widget useReset(WaitReset use, {bool primary = false}) => Button(
      label: _useLabel(use),
      primary: primary,
      filled: true,
      onPressed: () => unawaited(_useReset(use)),
    );
    // The yes: carrying on elsewhere; with nowhere else to go, the reset.
    final resetFirst = alternative == null ? resets.firstOrNull : null;
    final Widget? primary = alternative != null
        ? Button(
            label: 'Continue on ${alternative.providerName}',
            primary: true,
            onPressed: _busy
                ? null
                : () => unawaited(_continue(waiting, options!)),
          )
        : resetFirst != null
        ? useReset(resetFirst, primary: true)
        : null;
    final others = [
      for (final use in resets)
        if (!identical(use, resetFirst)) useReset(use),
      if (options?.noOtherProvider == true)
        Button(
          label: 'Sign in…',
          filled: true,
          onPressed: () => AppScope.openProviders(context),
        ),
    ];
    final tryNow = waiting.isEmpty
        ? null
        : TryNow(wait: '', waiting: waiting, filled: true);
    // On a phone (an iPad's narrow window too) the thumb row holds Try now
    // and the yes; the other ways forward are in the page, full width,
    // where they're seen rather than hidden in a menu.
    final phone = isPhoneLayout(context);
    final line = _error != null
        ? CardLine(_error!, color: palette.danger)
        : detail != null
        ? CardLine(detail, color: palette.textMuted)
        : null;
    // Standing alone on a phone's or focus mode's foot, Try now and the yes
    // are the foot's (answerNow); the card keeps the other ways.
    final rowAtFoot = bareInDock && primary != null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (phone)
          for (final other in others) ...[
            ConstrainedBox(
              constraints: const BoxConstraints(minHeight: phoneThumbRow),
              child: other,
            ),
            const SizedBox(height: Space.s),
          ],
        if (!rowAtFoot)
          CardRow(
            line: line,
            quiet: [?tryNow, if (!phone) ...others],
            primary: primary,
          )
        else if (line != null || (!phone && others.isNotEmpty))
          CardRow(line: line, quiet: [if (!phone) ...others]),
      ],
    );
  }
}
