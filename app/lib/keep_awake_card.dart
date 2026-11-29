import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'card_answer.dart' show CardAnswer, PublishesAnswer;
import 'claktory_identity.dart' show claktoryName;
import 'controls.dart';
import 'decision.dart' show CardRow;
import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'settings_shell.dart' show SettingsLink;
import 'tell_rivet.dart' show ErrorLine;

/// Needs you's question while Workspace.keep_awake.ask: whether
/// Claktory keeps its Mac awake while agents work, only on power and
/// with the lid open.
const keepAwakeTitle = "Keep your agents working while you're away?";

/// Whether [backend]'s Claktory runs on Linux: its Sleep rows say "this
/// computer", and any of the person's devices turns its lid setting on.
bool backendOnLinux(Backend backend) =>
    backend.workspace.workspace.os == 'linux';

/// The computer Claktory runs on: "this Mac" (or "this computer" on Linux)
/// on that computer itself, else its Claktory's name ("Studio"), since a
/// phone isn't "this Mac".
String keepAwakeMac(Backend backend) =>
    backend.localBackend && backend.target == null
    ? (backendOnLinux(backend) ? 'this computer' : 'this Mac')
    : claktoryName(backend);

/// What a yes does: the line under the question's title, and how a yes
/// ended.
String keepAwakeSummary(Backend backend) =>
    'Agents keep working while ${keepAwakeMac(backend)} is plugged in with '
    'its lid open.';

/// Settings' switch, its note on a laptop, and while it holds.
String keepAwakeLabel(Backend backend) =>
    'Keep ${keepAwakeMac(backend)} awake while agents work';
const keepAwakeNote = "Only while it's plugged in with its lid open.";
String keepAwakeHolding(Backend backend) =>
    'Keeping ${keepAwakeMac(backend)} awake now';

/// On instead while agents work, but on battery: nothing holds it.
String keepAwakeOnBattery(Backend backend) =>
    'On battery, so ${keepAwakeMac(backend)} can sleep. Plug it in to keep '
    'agents working.';

/// How it ended, once answered: what the Mac does now.
String keepAwakeAnswered(Backend backend, KeepAwake keep) {
  if (keep.on) return keepAwakeSummary(backend);
  final mac = keepAwakeMac(backend);
  // A Claktory's name as it was typed ("studio"), never capitalized.
  final named = mac.startsWith('this ') ? 'T${mac.substring(1)}' : mac;
  return '$named sleeps as usual.';
}

/// The answers: Keep it awake is SetKeepAwake on, Let it sleep off (as a
/// dismissal would be).
class KeepAwakeCard extends StatefulWidget {
  const KeepAwakeCard({super.key});

  @override
  State<KeepAwakeCard> createState() => _KeepAwakeCardState();
}

class _KeepAwakeCardState extends State<KeepAwakeCard> with PublishesAnswer {
  var _busy = false;
  String? _failure;

  /// [rethrowing] for focus mode's keys: refused, it throws too.
  Future<void> _answer(bool on, {bool rethrowing = false}) async {
    final backend = AppScope.of(context);
    setState(() {
      _busy = true;
      _failure = null;
    });
    try {
      await backend.setKeepAwake(on);
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _failure = failure.message);
      if (rethrowing) rethrow;
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  CardAnswer answerNow() => CardAnswer(
    key: 'keepAwake',
    docked: false,
    yes: 'Keep it awake',
    no: 'Let it sleep',
    busy: _busy,
    error: _failure,
    onYes: _busy ? null : () => _answer(true, rethrowing: true),
    onNo: _busy ? null : (_) => _answer(false, rethrowing: true),
    rowDocked: bareInDock,
  );

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    publishAnswer();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        // Where it changes later, a link in the line at the row's start;
        // the no, filled, then the yes, last. In focus mode's dock the
        // dock has the answers, so only the line.
        if (bareInDock)
          SettingsLink(
            before: 'You can change this in ',
            label: 'Settings → General',
            after: '.',
            section: 'general',
            setting: 'keep-awake',
            style: TypeScale.of(context).caption
                .copyWith(color: palette.textMuted),
            inCard: true,
          )
        else
          CardRow(
            line: SettingsLink(
              before: 'You can change this in ',
              label: 'Settings → General',
              after: '.',
              section: 'general',
              setting: 'keep-awake',
              style: TypeScale.of(context).caption
                  .copyWith(color: palette.textMuted),
              inCard: true,
            ),
            quiet: [
              Button(
                label: 'Let it sleep',
                filled: true,
                onPressed: _busy ? null : () => _answer(false),
              ),
            ],
            primary: Button(
              label: 'Keep it awake',
              primary: true,
              onPressed: _busy ? null : () => _answer(true),
            ),
          ),
        if (_failure case final failure?) ...[
          const SizedBox(height: Space.s),
          ErrorLine(
            "Couldn't keep ${keepAwakeMac(AppScope.of(context))} awake: "
            '$failure',
            about: backendOnLinux(AppScope.of(context))
                ? 'Keeping the computer awake:'
                : 'Keeping the Mac awake:',
          ),
        ],
      ],
    );
  }
}
