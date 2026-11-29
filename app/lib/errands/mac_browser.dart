// Claktory's browser on the Mac itself (Workspace.mac_browser): Settings →
// Claktory's browser's first section, Run on this Mac, in each of its
// states; the one-time offer in Needs you; and, on the Mac Claktory runs
// on, the guide beside System Settings while macOS waits for the person to
// allow Claktory Browser (MacBrowserGuide.swift), and the window brought
// back once they have.
import 'dart:async';

import 'package:clock/clock.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../backend.dart';
import '../card_answer.dart' show CardAnswer, PublishesAnswer;
import '../controls.dart';
import '../decision.dart' show CardLine, CardRow;
import '../identity.dart';
import '../mobile/metrics.dart' show TypeScale;
import '../mobile/presentation.dart' show SheetAction, showActions;
import '../protocol/factory/v1/factory.pb.dart';
import '../scope.dart';
import '../settings_shell.dart' show SettingAnchor;
import '../tell_rivet.dart' show ErrorLine, TellRivet;
import '../usage.dart' show formatAge;

/// Settings' section for Claktory's browser, and the anchor of Run on this
/// Mac in it, as links and the offer's What it adds open them.
const macBrowserSettings = "claktory's browser";
const macBrowserAnchor = 'run-on-this-mac';

/// Whether this app runs on the Mac its Claktory runs on: only there can
/// it open System Settings for Claktory Browser.
bool onClaktoryMac(Backend backend) =>
    backend.localBackend && backend.target == null;

/// The Mac by its name, for a device that isn't it; "your Mac" while the
/// Claktory hasn't said.
String macBrowserMac(MacBrowser mac) =>
    mac.macName.isEmpty ? 'your Mac' : mac.macName;

/// The section's title: this Mac on the Mac itself, the Mac by name
/// elsewhere.
String macBrowserTitle(Backend backend, MacBrowser mac) =>
    onClaktoryMac(backend) ? 'Run on this Mac' : 'Run on ${macBrowserMac(mac)}';

const macBrowserWhy =
    "Sites see a real Mac, so they're far less likely to block your agents "
    'as bots.';
const macBrowserAdds = [
  "A hidden user for the browser, which can't sign in or open your files",
  'Rules that keep it away from the other devices on your network',
  'Its own copy of Chrome, kept up to date',
];
const macBrowserWithout =
    'Remove takes all of it away. Without it, agents can still use the '
    'browser, but more sites take them for bots.';
const macBrowserPassword = 'macOS asks for your password or Touch ID once.';
const macBrowserGuideTitle = 'Turn on Claktory Browser';
const macBrowserGuideBody =
    'In System Settings, under Allow in the Background, turn on Claktory '
    'Browser. macOS then asks for your password or Touch ID.';
const macBrowserGuideWaiting = 'Waiting for you to turn it on…';
const macBrowserCarriesOn =
    "You can close Settings. Setup carries on, and agents can still use the "
    "browser until it's done.";
const macBrowserRemoveTitle = "Remove the browser's setup from this Mac?";
const macBrowserRemoveBody =
    'Claktory deletes the hidden user, the network rules and its Chrome. '
    'Agents will need to sign in to sites again, but can still use the '
    'browser.';

/// Off the Mac: where to finish, and what to do there.
String macBrowserFinishTitle(MacBrowser mac) =>
    'Finish on ${macBrowserMac(mac)}';
const macBrowserFinishBody =
    'Open System Settings → General → Login Items & Extensions and turn on '
    'Claktory Browser.';
String macBrowserFinishWaiting(MacBrowser mac) =>
    'Waiting for ${macBrowserMac(mac)}…';
String macBrowserFinishThere(MacBrowser mac) =>
    'You finish on ${macBrowserMac(mac)}, with its password or Touch ID.';

/// "Setting up · about 2 min left", from the backend's estimate.
String macBrowserSettingUp(int secondsLeft) {
  if (secondsLeft <= 0) return 'Setting up';
  if (secondsLeft < 60) return 'Setting up · less than a minute left';
  return 'Setting up · about ${(secondsLeft / 60).round()} min left';
}

/// The Chrome step: "Chrome · 120 of 210 MB" while its size is known.
String macBrowserChromeStep(MacBrowser mac) {
  final total = mac.chromeTotal.toInt();
  if (total <= 0) return 'Chrome';
  int mb(int bytes) => (bytes / 1e6).round();
  return 'Chrome · ${mb(mac.chromeBytes.toInt())} of ${mb(total)} MB';
}

/// Chrome's version as people read it: its first three parts.
String macBrowserChromeVersion(String version) =>
    version.split('.').take(3).join('.');

/// Why it isn't running, in one sentence.
String macBrowserProblemText(MacBrowserProblem problem) {
  const notRunning = 'Not running: ';
  const still = ' Agents can still use the browser.';
  return switch (problem) {
    MacBrowserProblem.MAC_BROWSER_PROBLEM_NETWORK =>
      "${notRunning}it couldn't be kept away from the other devices on "
          'your network.$still',
    MacBrowserProblem.MAC_BROWSER_PROBLEM_CLIPBOARD =>
      '${notRunning}it could read your clipboard.$still',
    MacBrowserProblem.MAC_BROWSER_PROBLEM_SCREEN =>
      '${notRunning}it could see your screen.$still',
    MacBrowserProblem.MAC_BROWSER_PROBLEM_POLICY =>
      "${notRunning}Chrome ignored Claktory's settings.$still",
    MacBrowserProblem.MAC_BROWSER_PROBLEM_FILES =>
      '${notRunning}it could reach your home folder, or the records that '
          'let your iPhone connect to this Mac.$still',
    MacBrowserProblem.MAC_BROWSER_PROBLEM_DOWNLOAD =>
      "Couldn't download Chrome. Check your connection and try again.",
    MacBrowserProblem.MAC_BROWSER_PROBLEM_SIGNATURE =>
      "The downloaded Chrome isn't signed by Google, so Claktory didn't "
          'install it.',
    MacBrowserProblem.MAC_BROWSER_PROBLEM_DISK =>
      'Not enough space. Chrome needs about 1 GB free on this Mac.',
    MacBrowserProblem.MAC_BROWSER_PROBLEM_MANAGED =>
      "Your organization manages this Mac and doesn't allow this setup.",
    _ => "${notRunning}setup didn't finish.$still",
  };
}

/// The safety test's findings, which Test again runs again.
bool _testFailed(MacBrowserProblem problem) => const {
  MacBrowserProblem.MAC_BROWSER_PROBLEM_NETWORK,
  MacBrowserProblem.MAC_BROWSER_PROBLEM_CLIPBOARD,
  MacBrowserProblem.MAC_BROWSER_PROBLEM_SCREEN,
  MacBrowserProblem.MAC_BROWSER_PROBLEM_POLICY,
  MacBrowserProblem.MAC_BROWSER_PROBLEM_FILES,
}.contains(problem);

/// What Remove reports still there, in words: "the hidden user and
/// Chrome".
String macBrowserLeft(List<String> left) {
  final names = [
    for (final it in left)
      switch (it) {
        'hidden_user' => 'the hidden user',
        'network_rules' => 'the network rules',
        'chrome' => 'Chrome',
        'policy' => "Chrome's settings",
        'background_item' => 'Claktory Browser in System Settings',
        _ => it,
      },
  ];
  if (names.length < 2) return names.join();
  return '${names.sublist(0, names.length - 1).join(', ')} and ${names.last}';
}

/// What the last Remove did; null when there's been none since Set up.
String? macBrowserRemovedText(MacBrowser mac) {
  if (!mac.hasRemoved() || mac.removed.removedMs <= 0) return null;
  final removed = mac.removed;
  if (removed.left.isEmpty) {
    return 'Removed. The hidden user, network rules and Chrome are gone.';
  }
  final reason = removed.leftReason.trim();
  return 'Removed, except ${macBrowserLeft(removed.left)}'
      '${reason.isEmpty ? '.' : ': $reason${reason.endsWith('.') ? '' : '.'}'}';
}

Future<void> _send(Backend backend, ClientMessage message) =>
    backend.sendMacBrowser(message);

Future<void> macBrowserSetUp(Backend backend) =>
    _send(backend, ClientMessage(setUpMacBrowser: SetUpMacBrowser()));

Future<void> macBrowserCancel(Backend backend) => _send(
  backend,
  ClientMessage(cancelMacBrowserSetup: CancelMacBrowserSetup()),
);

/// Remove…: asks once, then removes; whether it was asked to.
Future<bool> macBrowserRemove(BuildContext context, Backend backend) async {
  final sure = await showActions<bool>(
    context,
    title: macBrowserRemoveTitle,
    message: macBrowserRemoveBody,
    actions: const [SheetAction('Remove', true, destructive: true)],
  );
  if (sure != true) return false;
  await _send(backend, ClientMessage(removeMacBrowser: RemoveMacBrowser()));
  return true;
}

/// Settings → Claktory's browser → Run on this Mac, in each state.
class MacBrowserSection extends StatefulWidget {
  const MacBrowserSection({super.key, required this.mac});

  final MacBrowser mac;

  @override
  State<MacBrowserSection> createState() => _MacBrowserSectionState();
}

class _MacBrowserSectionState extends State<MacBrowserSection> {
  var _busy = false;
  String? _failure;

  /// "tested 2 min ago" stays true as the minutes pass.
  Timer? _minute;

  @override
  void initState() {
    super.initState();
    _minute = Timer.periodic(const Duration(minutes: 1), (_) {
      if (mounted &&
          widget.mac.state == MacBrowserState.MAC_BROWSER_STATE_READY) {
        setState(() {});
      }
    });
  }

  @override
  void dispose() {
    _minute?.cancel();
    super.dispose();
  }

  Future<void> _run(Future<void> Function(Backend backend) request) async {
    final backend = AppScope.of(context);
    setState(() {
      _busy = true;
      _failure = null;
    });
    try {
      await request(backend);
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _failure = failure.message);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _setUp() => unawaited(_run(macBrowserSetUp));
  void _cancel() => unawaited(_run(macBrowserCancel));
  void _remove() =>
      unawaited(_run((backend) => macBrowserRemove(context, backend)));
  void _testAgain() => unawaited(
    _run(
      (backend) => _send(
        backend,
        ClientMessage(testMacBrowserAgain: TestMacBrowserAgain()),
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final backend = AppScope.of(context);
    final mac = widget.mac;
    final here = onClaktoryMac(backend);
    final body = type.body.copyWith(color: palette.text);
    final muted = type.body.copyWith(color: palette.textMuted);
    final caption = type.caption.copyWith(color: palette.textMuted);

    Widget status(Widget lead, String text, {Color? color}) => Row(
      children: [
        SizedBox(width: 14, child: Center(child: lead)),
        const SizedBox(width: Space.s),
        Expanded(
          child: Text(text, style: muted.copyWith(color: color)),
        ),
      ],
    );
    Button button(
      String label,
      VoidCallback onPressed, {
      bool primary = false,
    }) => Button(
      label: label,
      primary: primary,
      filled: !primary,
      onPressed: _busy ? null : onPressed,
    );
    final remove = button('Remove…', _remove);
    TellRivet tellRivet() => TellRivet(
      error: mac.detail.isEmpty
          ? macBrowserProblemText(mac.problem)
          : '${macBrowserProblemText(mac.problem)}\n\n${mac.detail}',
      about: "Setting up Claktory's browser on the Mac:",
    );

    final List<Widget> children;
    switch (mac.state) {
      case MacBrowserState.MAC_BROWSER_STATE_WAITING_FOR_APPROVAL when here:
        children = [
          status(const LiveDot(), macBrowserGuideWaiting),
          Text(macBrowserGuideBody, style: body),
          CardRow(
            quiet: [button('Cancel', _cancel)],
            primary: button(
              'Open System Settings',
              () => unawaited(MacBrowserGuide.openSystemSettings()),
              primary: true,
            ),
          ),
        ];
      case MacBrowserState.MAC_BROWSER_STATE_WAITING_FOR_APPROVAL:
        children = [
          Text(
            macBrowserFinishTitle(mac),
            style: type.emphasis.copyWith(color: palette.text),
          ),
          Text(macBrowserFinishBody, style: body),
          status(const LiveDot(), macBrowserFinishWaiting(mac)),
          CardRow(quiet: [button('Cancel setup', _cancel)]),
        ];
      case MacBrowserState.MAC_BROWSER_STATE_SETTING_UP:
        final step = mac.step;
        _StepState stateOf(MacBrowserStep it) => step.value > it.value
            ? _StepState.done
            : step == it
            ? _StepState.now
            : _StepState.toCome;
        final chrome = stateOf(MacBrowserStep.MAC_BROWSER_STEP_CHROME);
        final total = mac.chromeTotal.toInt();
        children = [
          status(const LiveDot(), macBrowserSettingUp(mac.secondsLeft)),
          Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: Space.xs,
            children: [
              const _Step('Turned on in System Settings', _StepState.done),
              _Step(
                'Hidden user and network rules',
                stateOf(MacBrowserStep.MAC_BROWSER_STEP_USER_AND_RULES),
              ),
              _Step(
                chrome == _StepState.toCome
                    ? 'Chrome'
                    : macBrowserChromeStep(mac),
                chrome,
                progress: chrome == _StepState.now && total > 0
                    ? (mac.chromeBytes.toInt() / total).clamp(0.0, 1.0)
                    : null,
              ),
              _Step(
                'Safety test',
                stateOf(MacBrowserStep.MAC_BROWSER_STEP_SAFETY_TEST),
              ),
            ],
          ),
          CardRow(
            line: Text(macBrowserCarriesOn, style: caption),
            quiet: [button('Cancel', _cancel)],
          ),
        ];
      case MacBrowserState.MAC_BROWSER_STATE_READY:
        final tested = mac.testedMs.toInt();
        final version = macBrowserChromeVersion(mac.chromeVersion);
        children = [
          status(
            Dot(color: palette.signal),
            tested > 0 ? 'On · tested ${formatAge(tested, clock.now())}' : 'On',
            color: palette.text,
          ),
          _Facts([
            if (mac.graphics.isNotEmpty)
              ('What sites see', 'A Mac with ${mac.graphics} graphics'),
            if (version.isNotEmpty)
              ('Chrome', mac.chromeCurrent ? '$version · up to date' : version),
            ('Your other devices', 'Out of its reach · tested'),
          ]),
          CardRow(
            line: Text('Tested again every time it starts.', style: caption),
            quiet: [remove],
          ),
        ];
      case MacBrowserState.MAC_BROWSER_STATE_FAILED:
        final problem = mac.problem;
        final test = _testFailed(problem);
        children = [
          _Problem(macBrowserProblemText(problem)),
          switch (problem) {
            MacBrowserProblem.MAC_BROWSER_PROBLEM_DOWNLOAD ||
            MacBrowserProblem.MAC_BROWSER_PROBLEM_DISK => CardRow(
              quiet: [button('Cancel', _cancel)],
              primary: button('Try again', _setUp, primary: true),
            ),
            MacBrowserProblem.MAC_BROWSER_PROBLEM_SIGNATURE => CardRow(
              quiet: [tellRivet()],
              primary: button('Try again', _setUp, primary: true),
            ),
            MacBrowserProblem.MAC_BROWSER_PROBLEM_MANAGED => CardRow(
              quiet: [button('Remove', _remove)],
            ),
            _ => CardRow(
              line: Text(
                test
                    ? "Rivet can look at the test's details."
                    : 'Rivet can look at what went wrong.',
                style: caption,
              ),
              quiet: [tellRivet(), remove],
              primary: test
                  ? button('Test again', _testAgain, primary: true)
                  : button('Try again', _setUp, primary: true),
            ),
          },
        ];
      case MacBrowserState.MAC_BROWSER_STATE_TURNED_OFF:
        children = [
          status(
            Dot(color: palette.textFaint),
            'Turned off in System Settings. Agents can still use the browser.',
          ),
          CardRow(
            quiet: [remove],
            primary: button('Turn on again…', _setUp, primary: true),
          ),
        ];
      case MacBrowserState.MAC_BROWSER_STATE_REMOVING:
        children = [status(const LiveDot(), 'Removing…')];
      default:
        final removed = macBrowserRemovedText(mac);
        final leftSome = mac.hasRemoved() && mac.removed.left.isNotEmpty;
        children = [
          status(Dot(color: palette.textFaint), removed ?? 'Not set up'),
          if (removed == null) ...[
            Text(macBrowserWhy, style: body),
            Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              spacing: Space.xs,
              children: [
                Text('Setting it up adds:', style: muted),
                for (final line in macBrowserAdds) _Bullet(line),
              ],
            ),
            Text(macBrowserWithout, style: muted),
          ],
          CardRow(
            line: Text(
              here ? macBrowserPassword : macBrowserFinishThere(mac),
              style: caption,
            ),
            quiet: [
              if (leftSome)
                TellRivet(
                  error: removed!,
                  about: "Removing Claktory's browser from the Mac:",
                ),
            ],
            primary: button('Set up…', _setUp, primary: true),
          ),
        ];
    }
    return SettingAnchor(
      id: macBrowserAnchor,
      child: Semantics(
        container: true,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: Space.s,
          children: [
            // As the page's other headings ("Agents' browsers").
            Padding(
              padding: const EdgeInsets.only(top: Space.l),
              child: Semantics(
                header: true,
                child: Text(
                  macBrowserTitle(backend, mac),
                  style: type.caption.copyWith(
                    color: palette.textMuted,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
            ),
            ...children,
            if (_failure case final failure?)
              ErrorLine(failure, about: "In Settings → Claktory's browser:"),
          ],
        ),
      ),
    );
  }
}

enum _StepState { done, now, toCome }

/// One step of the setup: ticked once done, live while it's under way,
/// a faint ring before; the Chrome step's download under it as a bar.
class _Step extends StatelessWidget {
  const _Step(this.text, this.state, {this.progress});

  final String text;
  final _StepState state;
  final double? progress;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final progress = this.progress;
    return Semantics(
      container: true,
      label: switch (state) {
        _StepState.done => '$text, done',
        _StepState.now => '$text, under way',
        _StepState.toCome => '$text, to come',
      },
      excludeSemantics: true,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              SizedBox(
                width: 14,
                height: 14,
                child: state == _StepState.now
                    ? const Center(child: LiveDot())
                    : CustomPaint(
                        painter: _StepMark(
                          done: state == _StepState.done,
                          color: state == _StepState.done
                              ? palette.signal
                              : palette.textFaint,
                        ),
                      ),
              ),
              const SizedBox(width: Space.s),
              Expanded(
                child: Text(
                  text,
                  style: type.body.copyWith(
                    color: state == _StepState.toCome
                        ? palette.textMuted
                        : palette.text,
                    fontFeatures: const [FontFeature.tabularFigures()],
                  ),
                ),
              ),
            ],
          ),
          if (progress != null)
            Padding(
              padding: const EdgeInsets.only(left: 14 + Space.s, top: Space.xs),
              child: Align(
                alignment: Alignment.centerLeft,
                child: Container(
                  width: 240,
                  height: 4,
                  alignment: Alignment.centerLeft,
                  decoration: BoxDecoration(
                    color: palette.selected,
                    borderRadius: BorderRadius.circular(2),
                  ),
                  child: FractionallySizedBox(
                    widthFactor: progress,
                    heightFactor: 1,
                    child: DecoratedBox(
                      decoration: BoxDecoration(
                        color: palette.signal,
                        borderRadius: BorderRadius.circular(2),
                      ),
                    ),
                  ),
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// A 14px ring, with a check in it once done.
class _StepMark extends CustomPainter {
  const _StepMark({required this.done, required this.color});

  final bool done;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final paint = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.25
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    canvas.drawCircle(size.center(Offset.zero), size.width / 2 - 1, paint);
    if (!done) return;
    final w = size.width;
    canvas.drawPath(
      Path()
        ..moveTo(w * 0.3, w * 0.52)
        ..lineTo(w * 0.45, w * 0.66)
        ..lineTo(w * 0.72, w * 0.36),
      paint,
    );
  }

  @override
  bool shouldRepaint(_StepMark old) => old.done != done || old.color != color;
}

class _Bullet extends StatelessWidget {
  const _Bullet(this.text);

  final String text;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final style = type.body.copyWith(color: palette.text);
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text('•  ', style: style.copyWith(color: palette.textFaint)),
        Expanded(child: Text(text, style: style)),
      ],
    );
  }
}

/// Ready's facts: what each is in caption, faint, beside its value.
class _Facts extends StatelessWidget {
  const _Facts(this.facts);

  final List<(String, String)> facts;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: Space.xs,
      children: [
        for (final (name, value) in facts)
          MergeSemantics(
            child: Wrap(
              spacing: Space.s,
              children: [
                SizedBox(
                  width: 160,
                  child: Text(
                    name,
                    style: type.body.copyWith(color: palette.textMuted),
                  ),
                ),
                Text(value, style: type.body.copyWith(color: palette.text)),
              ],
            ),
          ),
      ],
    );
  }
}

/// Why it isn't running, in a danger box: plainly, nothing to click past.
class _Problem extends StatelessWidget {
  const _Problem(this.text);

  final String text;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Container(
      padding: const EdgeInsets.all(Space.s),
      decoration: BoxDecoration(
        color: palette.danger.withValues(alpha: 0.08),
        border: Border.all(color: palette.danger.withValues(alpha: 0.4)),
        borderRadius: BorderRadius.circular(Radii.control),
      ),
      child: Text(
        text,
        style: type.body.copyWith(
          color: palette.text,
          fontWeight: FontWeight.w500,
        ),
      ),
    );
  }
}

/// Needs you's one-time offer: its title and what it says.
String macBrowserOfferTitle(Backend backend) => onClaktoryMac(backend)
    ? "Let Claktory's browser run on this Mac?"
    : "Let Claktory's browser run on your Mac?";

String macBrowserOfferBody(Workspace workspace, MacBrowser mac) {
  final agent = workspace.agents
      .where((agent) => agent.id == mac.offerAgentId)
      .firstOrNull;
  const rest =
      'Sites block your agents less often. It adds a hidden user, network '
      'rules and its own Chrome, and Remove takes them away.';
  return agent == null
      ? rest
      : "${agent.name} is starting Claktory's browser for the first time. "
            '$rest';
}

/// The offer's answers: What it adds opens the section, Not now dismisses
/// it for good, Set up… starts it (and shows the section, where it goes
/// on).
class MacBrowserOfferCard extends StatefulWidget {
  const MacBrowserOfferCard({super.key});

  @override
  State<MacBrowserOfferCard> createState() => _MacBrowserOfferCardState();
}

class _MacBrowserOfferCardState extends State<MacBrowserOfferCard>
    with PublishesAnswer {
  var _busy = false;
  String? _failure;

  Future<void> _answer(bool setUp, {bool rethrowing = false}) async {
    final backend = AppScope.of(context);
    setState(() {
      _busy = true;
      _failure = null;
    });
    try {
      if (setUp) {
        await macBrowserSetUp(backend);
        if (mounted) _open();
      } else {
        await _send(
          backend,
          ClientMessage(dismissMacBrowserOffer: DismissMacBrowserOffer()),
        );
      }
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _failure = failure.message);
      if (rethrowing) rethrow;
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _open() => AppScope.openSettingsAt(
    context,
    macBrowserSettings,
    setting: macBrowserAnchor,
  );

  @override
  CardAnswer answerNow() => CardAnswer(
    key: 'macBrowserOffer',
    docked: false,
    yes: 'Set up…',
    no: 'Not now',
    busy: _busy,
    error: _failure,
    onYes: _busy ? null : () => _answer(true, rethrowing: true),
    onNo: _busy ? null : (_) => _answer(false, rethrowing: true),
    rowDocked: bareInDock,
  );

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    final mac = backend.workspace.workspace.macBrowser;
    publishAnswer();
    final adds = Button(label: 'What it adds', filled: true, onPressed: _open);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (!onClaktoryMac(backend)) ...[
          CardLine(macBrowserFinishThere(mac)),
          const SizedBox(height: Space.s),
        ],
        if (bareInDock)
          Align(alignment: AlignmentDirectional.centerStart, child: adds)
        else
          CardRow(
            line: adds,
            quiet: [
              Button(
                label: 'Not now',
                filled: true,
                onPressed: _busy ? null : () => _answer(false),
              ),
            ],
            primary: Button(
              label: 'Set up…',
              primary: true,
              onPressed: _busy ? null : () => _answer(true),
            ),
          ),
        if (_failure case final failure?) ...[
          const SizedBox(height: Space.s),
          ErrorLine(
            "Couldn't set up Claktory's browser on the Mac: $failure",
            about: "Setting up Claktory's browser on the Mac:",
          ),
        ],
      ],
    );
  }
}

/// On the Mac Claktory runs on: while Claktory Browser waits for the
/// person's approval, System Settings at Login Items and the guide beside
/// it (MacBrowserGuide.swift); once they've allowed it, the guide closes
/// and the window comes to the front at the section, where setup goes on.
class MacBrowserGuide extends StatefulWidget {
  const MacBrowserGuide({super.key, required this.child});

  final Widget child;

  static const _channel = MethodChannel('claktory/mac-browser-guide');

  /// A wait older than this was left from before (a restart, a day
  /// away): it shows in the section, but opens nothing by itself.
  static const fresh = Duration(hours: 1);

  /// System Settings at Login Items & Extensions.
  static Future<void> openSystemSettings() async {
    try {
      await _channel.invokeMethod<void>('openSystemSettings');
    } on MissingPluginException {
      // Not a Mac.
    } on PlatformException {
      // Nothing to show.
    }
  }

  @override
  State<MacBrowserGuide> createState() => _MacBrowserGuideState();
}

class _MacBrowserGuideState extends State<MacBrowserGuide>
    with WidgetsBindingObserver {
  Backend? _backend;

  /// The wait whose guide shows (its since_ms), and the ones already
  /// shown in this run, never opened again.
  int? _showing;
  final _shown = <int>{};

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    MacBrowserGuide._channel.setMethodCallHandler(_fromPanel);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final backend = AppScope.of(context);
    if (backend == _backend) return;
    _backend?.workspace.removeListener(_changed);
    _backend = backend;
    backend.workspace.addListener(_changed);
    scheduleMicrotask(_changed);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    MacBrowserGuide._channel.setMethodCallHandler(null);
    _backend?.workspace.removeListener(_changed);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) _changed();
  }

  Future<Object?> _fromPanel(MethodCall call) async {
    if (call.method == 'cancel') {
      final backend = _backend;
      if (backend != null) {
        try {
          await macBrowserCancel(backend);
        } on RequestFailure {
          // The section says why, with the state as it is.
        }
      }
    }
    return null;
  }

  void _changed() {
    final backend = _backend;
    if (!mounted ||
        backend == null ||
        defaultTargetPlatform != TargetPlatform.macOS ||
        !onClaktoryMac(backend)) {
      return;
    }
    final workspace = backend.workspace.workspace;
    final mac = workspace.hasMacBrowser() ? workspace.macBrowser : null;
    final waiting =
        mac?.state == MacBrowserState.MAC_BROWSER_STATE_WAITING_FOR_APPROVAL;
    final showing = _showing;
    if (showing != null && !(waiting && mac!.sinceMs.toInt() == showing)) {
      _showing = null;
      unawaited(_invoke('close'));
      // Allowed: back to Claktory, where setup goes on (or says why it
      // can't). Cancelled, nothing comes forward.
      if (const {
        MacBrowserState.MAC_BROWSER_STATE_SETTING_UP,
        MacBrowserState.MAC_BROWSER_STATE_READY,
        MacBrowserState.MAC_BROWSER_STATE_FAILED,
      }.contains(mac?.state)) {
        unawaited(_invoke('front'));
        AppScope.openSettingsAt(
          context,
          macBrowserSettings,
          setting: macBrowserAnchor,
        );
      }
    }
    if (!waiting || _showing != null) return;
    final since = mac!.sinceMs.toInt();
    final age = clock.now().difference(
      DateTime.fromMillisecondsSinceEpoch(since),
    );
    // Started from another device while this one was away: shown when the
    // window is next in use.
    final active =
        WidgetsBinding.instance.lifecycleState == null ||
        WidgetsBinding.instance.lifecycleState == AppLifecycleState.resumed;
    if (_shown.contains(since) || age > MacBrowserGuide.fresh || !active) {
      return;
    }
    _shown.add(since);
    _showing = since;
    unawaited(
      _invoke('show', {
        'title': macBrowserGuideTitle,
        'body': macBrowserGuideBody,
        'row': 'Claktory Browser',
        'waiting': macBrowserGuideWaiting,
        'open': 'Open System Settings',
        'cancel': 'Cancel',
      }),
    );
  }

  Future<void> _invoke(String method, [Object? arguments]) async {
    try {
      await MacBrowserGuide._channel.invokeMethod<void>(method, arguments);
    } on MissingPluginException {
      // An app without the guide: the section says what to do.
    } on PlatformException {
      // The same.
    }
  }

  @override
  Widget build(BuildContext context) => widget.child;
}
