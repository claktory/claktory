// Needs you's item for the agents and chats waiting on one
// provider's usage limit or credit (Workspace.provider_waits), opened: the
// ways forward, all from the waiters themselves. Continue on another
// provider (for all of them, the count asked first), a usage reset the
// provider's accounts have, Try now, or Sign in… to another provider when
// there's none to carry on with.
import 'dart:async';

import 'package:flutter/widgets.dart';

import 'backend.dart' show RequestFailure;
import 'card_answer.dart' show AnswerNotSent, CardAnswer, PublishesAnswer;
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

  @override
  CardAnswer? answerNow() {
    final waiting = firstWaiter(widget.wait);
    final options = usageWaitOptions(context, waiting);
    final alternative = options?.alternative;
    if (alternative == null) return null;
    return CardAnswer(
      key: 'usage:${widget.wait.providerId}',
      docked: false,
      yes: 'Continue on ${alternative.providerName}',
      no: '',
      busy: _busy,
      error: _error,
      onYes: _busy
          ? null
          : () => _continue(waiting, options!, rethrowing: true),
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final workspace = AppScope.of(context).workspace.workspace;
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
    final resets = [
      for (final meter in providerWaitMeters(workspace, wait))
        for (final reset in resetsLeft(meter))
          if (reset.usable) (meter: meter, reset: reset),
    ];
    Widget useReset(WaitReset use, {bool primary = false}) => Button(
      label: 'Use ${inSentence(use.reset.label)}…',
      primary: primary,
      filled: true,
      onPressed: () => unawaited(
        useResetDialog(context, meter: use.meter, reset: use.reset),
      ),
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
        CardRow(
          line: line,
          quiet: [?tryNow, if (!phone) ...others],
          primary: primary,
        ),
      ],
    );
  }
}
