import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;

import 'package:crypto/crypto.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'approve_elsewhere.dart';
import 'backend.dart' show Backend, RequestFailure;
import 'card_answer.dart' show CardAnswer, PublishesAnswer;
import 'claktory_problem.dart'
    show ClaktoryProblemPage, ProblemAction, ProblemText;
import 'controls.dart';
import 'decision.dart' show CardLine, CardRow;
import 'devices.dart' show thisDeviceKind;
import 'identity.dart';
import 'markdown.dart' show CodeBlock;
import 'mobile/haptics.dart';
import 'mobile/input.dart' show InputKind;
import 'mobile/metrics.dart' show TypeScale;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'transcript.dart' show deviceGlyph;
import 'visible_codes.dart' show nameInText;

/// The four digits a new device shows while it waits to be allowed, and
/// the Claktory it asks shows too (PendingDevice.number): worked out on
/// each side from both endpoint ids ([backendId], [deviceId], lowercase
/// hex) and the pairing code's [token], so a device that copied the code,
/// with a key of its own, shows other digits.
String pairingNumber({
  required String backendId,
  required String deviceId,
  required String token,
}) {
  final tokenHash = sha256.convert(utf8.encode(token)).toString();
  final digest = sha256
      .convert(
        utf8.encode('claktory pairing\n$backendId\n$deviceId\n$tokenHash'),
      )
      .bytes;
  final value = digest[0] << 24 | digest[1] << 16 | digest[2] << 8 | digest[3];
  return (value % 10000).toString().padLeft(4, '0');
}

/// This device waits for the person to allow it on the Claktory it used a
/// code for: what the backend said ([pending]) and the digits to compare.
class PairingWait {
  const PairingWait(this.pending, this.number);

  final PairingPending pending;
  final String number;
}

/// The digits both sides show, large and spaced, to compare at a glance.
class PairingDigits extends StatelessWidget {
  const PairingDigits(this.number, {super.key});

  final String number;

  @override
  Widget build(BuildContext context) {
    // A waiting device's digits never show on Windows (approve_elsewhere.dart).
    if (approvesElsewhere) return const ApproveElsewhere();
    final palette = Palette.of(context);
    return Semantics(
      label: 'Number ${number.split('').join(' ')}',
      excludeSemantics: true,
      child: Text(
        number,
        textAlign: TextAlign.center,
        style: TextStyle(
          fontFamily: TextStyles.mono,
          fontSize: 28,
          height: 1.2,
          fontWeight: FontWeight.w500,
          letterSpacing: 10,
          color: palette.text,
          fontFeatures: const [FontFeature.tabularFigures()],
        ),
      ),
    );
  }
}

/// [command] in a code block, with Copy.
class AllowCommand extends StatefulWidget {
  const AllowCommand(this.command, {super.key});

  final String command;

  @override
  State<AllowCommand> createState() => _AllowCommandState();
}

class _AllowCommandState extends State<AllowCommand> {
  var _copied = false;

  @override
  Widget build(BuildContext context) => Row(
    children: [
      Expanded(
        child: isPhoneLayout(context)
            ? _WrappedCommand(widget.command)
            : CodeBlock(widget.command, copy: false),
      ),
      const SizedBox(width: Space.s),
      Button(
        label: _copied ? 'Copied' : 'Copy',
        onPressed: () {
          Clipboard.setData(ClipboardData(text: widget.command));
          setState(() => _copied = true);
        },
      ),
    ],
  );
}

/// A command on a phone: CodeBlock's box, wrapped onto more lines (broken
/// anywhere) rather than scrolled sideways out of sight, so what Copy
/// copies can be read (Lucy 49057).
class _WrappedCommand extends StatelessWidget {
  const _WrappedCommand(this.command);

  final String command;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Container(
      decoration: BoxDecoration(
        color: palette.sidebar,
        borderRadius: BorderRadius.circular(Radii.panel),
        border: Border.all(color: palette.hairline),
      ),
      padding: const EdgeInsets.symmetric(
        horizontal: Space.m,
        vertical: Space.s + 2,
      ),
      child: Semantics(
        label: command,
        excludeSemantics: true,
        // A zero-width space after every character lets it break
        // anywhere; Copy copies [command] itself.
        child: Text(
          command.characters.join('\u200B'),
          style: TypeScale.of(context).code.copyWith(color: palette.text),
        ),
      ),
    );
  }
}

/// This device used a pairing code and waits for the person to allow it
/// on that Claktory: the number to compare with the one it shows, and
/// Cancel; turned away, why, and Use a new code. [onCancel] gives up on it.
class PairingWaitView extends StatefulWidget {
  const PairingWaitView({super.key, required this.onCancel});

  final VoidCallback onCancel;

  @override
  State<PairingWaitView> createState() => _PairingWaitViewState();
}

class _PairingWaitViewState extends State<PairingWaitView> {
  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: Listenable.merge([backend.pairing, backend.refused]),
      builder: (context, _) {
        final wait = backend.pairing.value;
        final refused = backend.refused.value;
        // The code's name, as the strip and the confirm sheet say it
        // (Zucchero's row 720); without one, the backend's hostname
        // rather than an address.
        final target = backend.target;
        // Whoever chose it (the account service's list, say), it reads
        // as a name: nothing in it turns the sentence around (row 1784).
        final named = target != null && target.name.isNotEmpty
            ? nameInText(target.name)
            : wait?.pending.machine.isNotEmpty ?? false
            ? nameInText(wait!.pending.machine)
            : target != null
            ? nameInText(target.label)
            : null;
        final machine = named ?? 'your Mac';
        if (refused != null) {
          return ClaktoryProblemPage(
            title: "Couldn't connect to $machine",
            body: [
              Text(
                refused,
                style: TextStyles.body.copyWith(color: palette.danger),
              ),
            ],
            primary: ProblemAction('Use a new code', widget.onCancel),
          );
        }
        return ClaktoryProblemPage(
          title: 'Waiting for $machine',
          body: [
            // The allowing device is never sent the digits: the person
            // types what this screen shows there, on a device that's
            // already in, never from a terminal.
            ProblemText(
              'Allow this $thisDeviceKind on $machine, or on another device '
              'that uses $machine, by typing the number this '
              '$thisDeviceKind shows there:',
            ),
            if (wait != null && wait.number.isNotEmpty) ...[
              const SizedBox(height: Space.m),
              PairingDigits(wait.number),
            ],
            const SizedBox(height: Space.m),
            const ProblemText(
              'No other device connected yet? Use one that’s signed in to '
              'your Claktory account.',
            ),
            // A Claktory on Windows never allows a device itself; signed in
            // again, it lets the first device in for 30 minutes
            // (approve_elsewhere.dart). This device can't tell what system
            // the Claktory runs on while it waits.
            const SizedBox(height: Space.s),
            ProblemText(windowsJoinText(named ?? 'your PC', thisDeviceKind)),
          ],
          // Taken back there too, so it leaves that Claktory's list at
          // once rather than when it runs out (#603).
          quiet: [
            ProblemAction('Cancel', () {
              backend.withdrawPairing();
              widget.onCancel();
            }),
          ],
        );
      },
    );
  }
}

/// What a device waiting on a Claktory on Windows does when nothing else
/// can allow it.
String windowsJoinText(String machine, String device) =>
    'On Windows? In Claktory on $machine, open Settings → Account, sign '
    'out, then sign in with the same email. Then this $device gets in within '
    'a minute.';

/// Whether [number] is a waiting device's number in full: four digits.
bool isDeviceNumber(String number) => RegExp(r'^\d{4}$').hasMatch(number);

/// How a waiting device is named (Fugo's rule 3): the name it gave itself,
/// quoted as its own words, never as Claktory's ("A device that calls
/// itself “Ana's iPhone”").
String deviceCallingItself(PendingDevice device) => device.name.isEmpty
    ? 'A device'
    : 'A device that calls itself “${nameInText(device.name)}”';

/// The four digits a waiting device shows, typed here to allow it (#352
/// P4): the backend compares them with the device's own, so only someone
/// who can see the device lets it in. Digits only, at most four.
class DeviceNumberField extends StatelessWidget {
  const DeviceNumberField({
    super.key,
    required this.controller,
    this.focusNode,
    this.onSubmitted,
    this.autofocus = false,
    this.semanticsLabel = 'Number on its screen',
    this.large = false,
  });

  final TextEditingController controller;
  final FocusNode? focusNode;
  final ValueChanged<String>? onSubmitted;
  final bool autofocus;

  /// The digits large and monospaced, as the other device shows them,
  /// where the field is the page's one task.
  final bool large;

  static const _largeDigits = TextStyle(
    fontFamily: TextStyles.mono,
    fontSize: 28,
    height: 1.2,
    fontWeight: FontWeight.w500,
    letterSpacing: 6,
    fontFeatures: [FontFeature.tabularFigures()],
  );

  /// Large digits grow with the text size up to about the largest body
  /// text, so four of them still fit a small phone's width.
  static const _largestScale = 2.0;

  static TextScaler _scaler(BuildContext context, {required bool large}) {
    final scaler = MediaQuery.textScalerOf(context);
    return large ? scaler.clamp(maxScaleFactor: _largestScale) : scaler;
  }

  /// What a screen reader calls it: where the number is.
  final String semanticsLabel;

  /// How wide the field is where it sits beside or under other things:
  /// room for all four digits and the caret at the text size it shows
  /// (Zucchero's row 265: at the largest, a fixed width hid one), and never
  /// narrower than [least].
  static double widthFor(
    BuildContext context, {
    double least = 96,
    bool large = false,
  }) {
    final body = TypeScale.of(context).body;
    final style = large ? body.merge(_largeDigits) : body;
    final digits = TextPainter(
      text: TextSpan(text: '00000', style: style),
      textDirection: TextDirection.ltr,
      textScaler: _scaler(context, large: large),
      maxLines: 1,
    )..layout();
    // The field's own padding and border, a phone's being the wider.
    final width = digits.width + 2 * Space.m + 2;
    digits.dispose();
    return math.max(least, width.ceilToDouble());
  }

  @override
  Widget build(BuildContext context) {
    final field = TextField(
      controller: controller,
      focusNode: focusNode,
      placeholder: '0000',
      style: large ? _largeDigits : null,
      // Never a one-time code's: the number is read off the new device's
      // screen, and one offered from Messages would be accepted unread.
      kind: InputKind.number,
      autofocus: autofocus,
      semanticsLabel: semanticsLabel,
      inputFormatters: [
        FilteringTextInputFormatter.digitsOnly,
        LengthLimitingTextInputFormatter(4),
      ],
      // A number pad has no Done key: scrolled into view, the field brings
      // Allow under it into sight too.
      scrollPadding: const EdgeInsets.fromLTRB(20, 20, 20, 160),
      onSubmitted: onSubmitted,
    );
    if (!large) return field;
    return MediaQuery.withClampedTextScaling(
      maxScaleFactor: _largestScale,
      child: field,
    );
  }
}

/// Whether [a] and [b] are the same request to be allowed: the same
/// device asking the same time, with the same number.
bool sameDeviceRequest(PendingDevice? a, PendingDevice? b) =>
    a != null &&
    b != null &&
    a.deviceId == b.deviceId &&
    a.number == b.number &&
    a.requestedMs == b.requestedMs;

/// Allows [device] with the [number] typed, or turns it away ([allow]
/// false); null when that went through, else why not, in the backend's
/// words (a wrong number, with the tries left) or, once it no longer
/// waits, [stoppedWaiting] ("… stopped waiting.").
Future<String?> decideDevice(
  Backend backend,
  PendingDevice device, {
  required bool allow,
  String number = '',
  String? stoppedWaiting,
}) async {
  try {
    if (allow) {
      await backend.approveDevice(device.deviceId, number);
    } else {
      await backend.denyDevice(device.deviceId);
    }
    return null;
  } on RequestFailure catch (failure) {
    return failure.code == ErrorCode.ERROR_CODE_NOT_FOUND
        ? stoppedWaiting ?? '${deviceCallingItself(device)} stopped waiting.'
        : failure.message;
  }
}

/// A waiting device's name in Needs you's head, always in quotes as its own
/// claim: “Matt's iPad”, or "A device" when it gave none.
String deviceHeadName(PendingDevice device) =>
    device.name.isEmpty ? 'A device' : '“${nameInText(device.name)}”';

/// What the head says after the name, in the role's place: "signed in as
/// you" when it showed it's signed in as the owner, else nothing.
String deviceHeadRole(PendingDevice device) =>
    device.signedIn ? 'signed in as you' : '';

/// What a waiting device asks, its request's title: "“Matt's iPad” wants to
/// connect".
String deviceRequestTitle(PendingDevice device) =>
    '${deviceHeadName(device)} wants to connect';

/// What Allow waits for, while the number isn't typed in full.
String deviceNumberWait(PendingDevice device) => device.name.isEmpty
    ? 'Type the number the device shows.'
    : 'Type the number ${deviceHeadName(device)} shows.';

/// The number field, to a screen reader, which reads no quotes.
String deviceNumberLabel(PendingDevice device) => device.name.isEmpty
    ? 'Number shown on the device'
    : 'Number shown on ${nameInText(device.name)}';

/// A device waiting to be allowed on this Claktory, as Needs you shows it:
/// who it is (unless a head above already says so), what it asks, what to
/// do if it isn't the person's in the warning box, the number its screen
/// shows to type, and Don't allow or Allow. Opened, the number field takes
/// the focus, so the digits go straight in. [device] null once it no
/// longer waits: how it ended here.
class AllowDeviceCard extends StatefulWidget {
  const AllowDeviceCard({super.key, required this.device});

  final PendingDevice? device;

  @override
  State<AllowDeviceCard> createState() => _AllowDeviceCardState();
}

class _AllowDeviceCardState extends State<AllowDeviceCard>
    with PublishesAnswer {
  final _number = TextEditingController();
  final _focus = FocusNode(debugLabel: 'device number');
  var _deciding = false;
  String? _error;

  /// How it ended here: Allowed, or Not allowed.
  String? _ended;

  /// The digits as the line last saw them: typing again takes a wrong
  /// number's error away.
  var _typed = '';

  @override
  void initState() {
    super.initState();
    _number.addListener(
      () => setState(() {
        if (_number.text == _typed) return;
        _typed = _number.text;
        if (!_deciding) _error = null;
      }),
    );
    _focusField();
  }

  /// The card shows only once the person opened its request, so the
  /// digits they type go in. Asked outright, after the frame: autofocus
  /// leaves it alone when what opened it (a row a Mac's click focuses, a
  /// chevron) already has the keys.
  void _focusField() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && widget.device != null && !approvesElsewhere) {
        _focus.requestFocus();
      }
    });
  }

  @override
  void didUpdateWidget(AllowDeviceCard old) {
    super.didUpdateWidget(old);
    // Another request, even from the same device (its id kept when it
    // pairs again): it starts afresh, with nothing typed for the last one
    // (Zucchero's row 264).
    final device = widget.device;
    if (device != null && !sameDeviceRequest(old.device, device)) {
      _number.clear();
      _error = null;
      _ended = null;
      _focusField();
    }
  }

  @override
  void dispose() {
    _number.dispose();
    _focus.dispose();
    super.dispose();
  }

  /// Allow and Don't allow for a dock drawing the card's row (a phone's
  /// thumb row above the keyboard, focus mode's foot): the card keeps its
  /// field, the dock its buttons, which stay in sight as the field scrolls.
  @override
  CardAnswer? answerNow() {
    final device = widget.device;
    if (device == null || approvesElsewhere) return null;
    final typed = isDeviceNumber(_number.text);
    return CardAnswer(
      key: 'device:${device.deviceId}',
      docked: false,
      rowDocked: bareInDock,
      yes: 'Allow',
      no: "Don't allow",
      busy: _deciding,
      error: _error,
      line: _error == null && !typed ? deviceNumberWait(device) : null,
      onYes: _deciding || !typed
          ? null
          : () => _decide(device, allow: true, rethrowing: true),
      onNo: _deciding
          ? null
          : (_) => _decide(device, allow: false, rethrowing: true),
    );
  }

  /// [rethrowing] for a dock's buttons: refused, it throws too.
  Future<void> _decide(
    PendingDevice device, {
    required bool allow,
    bool rethrowing = false,
  }) async {
    setState(() {
      _deciding = true;
      _error = null;
    });
    final error = await decideDevice(
      AppScope.of(context),
      device,
      allow: allow,
      number: _number.text,
    );
    if (!mounted) return;
    setState(() {
      _deciding = false;
      _error = error;
      if (error == null) _ended = allow ? 'Allowed.' : 'Not allowed.';
    });
    // A wrong number stays, selected, so typing again replaces it.
    if (error != null && allow) {
      unawaited(Haptics.warning());
      _number.selection = TextSelection(
        baseOffset: 0,
        extentOffset: _number.text.length,
      );
      _focus.requestFocus();
    }
    if (error != null && rethrowing) throw RequestFailure(error);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final device = widget.device;
    publishAnswer();
    if (device == null) {
      return Text(
        _error ?? _ended ?? 'It stopped waiting.',
        style: type.caption.copyWith(
          color: _error == null ? palette.textFaint : palette.danger,
        ),
      );
    }
    final typed = isDeviceNumber(_number.text);
    final ready = !_deciding && typed;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: Space.s,
      children: [
        // A head above already names it: Needs you's opened row, focus
        // mode's stage, a phone's page.
        if (!bare) _DeviceHead(device),
        Text(
          deviceRequestTitle(device),
          style: type.emphasis.copyWith(color: palette.text),
        ),
        const _DeviceWarning(
          "If you didn't just set up a new device, don't allow it. Someone "
          'may be using your email: secure it.',
        ),
        // Allowed on a phone or Mac, never here (approve_elsewhere.dart).
        if (approvesElsewhere)
          const ApproveElsewhere()
        else ...[
          Field(
            label: 'Number on its screen',
            child: Align(
              alignment: AlignmentDirectional.centerStart,
              child: SizedBox(
                width: DeviceNumberField.widthFor(
                  context,
                  least: 120,
                  large: touchFirst(context),
                ),
                child: DeviceNumberField(
                  large: touchFirst(context),
                  controller: _number,
                  focusNode: _focus,
                  semanticsLabel: deviceNumberLabel(device),
                  onSubmitted: (_) {
                    if (ready) _decide(device, allow: true);
                  },
                ),
              ),
            ),
          ),
          // On a dock's page its row is the dock's, under the thumb.
          // The dock's row says what Allow waits for; a refusal shows
          // here, by the number it's about, and is read out as it comes.
          if (bareInDock && _error != null)
            Semantics(
              liveRegion: true,
              child: CardLine(_error!, color: palette.danger),
            ),
          if (!bareInDock)
            CardRow(
              line: switch ((_error, _deciding, typed)) {
                (final error?, _, _) => CardLine(error, color: palette.danger),
                (null, true, _) => const CardLine('Sending…'),
                (null, false, false) => CardLine(deviceNumberWait(device)),
                (null, false, true) => null,
              },
              quiet: [
                Button(
                  label: "Don't allow",
                  filled: true,
                  onPressed: _deciding
                      ? null
                      : () => _decide(device, allow: false),
                ),
              ],
              primary: Button(
                label: 'Allow',
                primary: true,
                onPressed: ready ? () => _decide(device, allow: true) : null,
              ),
            ),
        ],
      ],
    );
  }
}

/// Who asks, where no row above says it: the device's glyph and
/// "“Matt's iPad” · signed in as you".
class _DeviceHead extends StatelessWidget {
  const _DeviceHead(this.device);

  final PendingDevice device;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final role = deviceHeadRole(device);
    return Row(
      children: [
        ExcludeSemantics(
          child: ExtensionGlyph(
            icon: deviceGlyph(device.kind),
            name: '',
            color: palette.textMuted,
          ),
        ),
        const SizedBox(width: Space.s),
        Flexible(
          child: Text.rich(
            TextSpan(
              children: [
                TextSpan(
                  text: deviceHeadName(device),
                  style: TextStyle(
                    color: palette.text,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                if (role.isNotEmpty)
                  TextSpan(
                    text: ' · $role',
                    style: TextStyle(color: palette.textMuted),
                  ),
              ],
            ),
            style: type.caption,
          ),
        ),
      ],
    );
  }
}

/// What to do if the device isn't the person's, in Claktory's warning box
/// (as the app access card's "Why Claktory asks you").
class _DeviceWarning extends StatelessWidget {
  const _DeviceWarning(this.text);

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
