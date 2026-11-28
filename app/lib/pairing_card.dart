import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'approve_elsewhere.dart';
import 'avatar.dart';
import 'backend.dart';
import 'card_answer.dart' show CardAnswer, PublishesAnswer;
import 'characters/character.dart';
import 'claktory_identity.dart' show claktoryName;
import 'connections.dart' show thisMacName;
import 'controls.dart';
import 'devices.dart' show PairingInstructions, PairingWay, pairingWayOf;
import 'extensions.dart' show logTime;
import 'identity.dart';
import 'pairing.dart' show DeviceNumberField, isDeviceNumber;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';

/// An agent adding one of the person's devices (Devices extension), in its
/// conversation: while it waits, the code to scan or copy, which only this
/// app gets (ShowPairingCode) and keeps only while the card shows, and how
/// long it still works; once a device used it, the number to compare and
/// Allow; then how it ended. A sibling of the secret request card.
class DevicePairingCard extends StatefulWidget {
  const DevicePairingCard(this.pairing, {super.key});

  final DevicePairing pairing;

  @override
  State<DevicePairingCard> createState() => _DevicePairingCardState();
}

class _DevicePairingCardState extends State<DevicePairingCard>
    with PublishesAnswer {
  Backend? _backend;

  /// The code, while it waits and has arrived.
  PairingCode? _code;

  /// Counts the asks for the code, so only the latest answer shows.
  var _asked = 0;

  /// Ticks the time left while it waits.
  Timer? _tick;
  var _copied = false;

  /// Cancel, Allow or Don't allow is on its way.
  var _deciding = false;
  String? _error;

  /// The number typed off the device's screen to allow it.
  final _number = TextEditingController();

  DevicePairing get pairing => widget.pairing;

  bool get _waiting =>
      pairing.state == DevicePairingState.DEVICE_PAIRING_STATE_WAITING;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final backend = AppScope.of(context);
    if (backend == _backend) return;
    _backend?.connected.removeListener(_connectedChanged);
    _backend = backend..connected.addListener(_connectedChanged);
    _code = null;
    _sync();
  }

  @override
  void didUpdateWidget(DevicePairingCard old) {
    super.didUpdateWidget(old);
    if (old.pairing.state != pairing.state || old.pairing.id != pairing.id) {
      _error = null;
      _sync();
    }
  }

  @override
  void dispose() {
    _number.dispose();
    _backend?.connected.removeListener(_connectedChanged);
    _tick?.cancel();
    super.dispose();
  }

  /// Asks for the code and ticks while it waits; forgets it once it
  /// doesn't.
  void _sync() {
    if (_waiting) {
      // Windows never asks for the code (approve_elsewhere.dart).
      if (_code == null && !approvesElsewhere) unawaited(_fetch());
      _tick ??= Timer.periodic(const Duration(seconds: 1), (_) {
        if (mounted) setState(() {});
      });
    } else {
      _asked++;
      _code = null;
      _copied = false;
      _tick?.cancel();
      _tick = null;
    }
  }

  /// Connected again: a backend that restarted has a new code, which
  /// replaces the one shown.
  void _connectedChanged() {
    if (_backend?.connected.value == true && _waiting && !approvesElsewhere) {
      unawaited(_fetch());
    }
  }

  Future<void> _fetch() async {
    final backend = _backend;
    if (backend == null) return;
    final asked = ++_asked;
    try {
      final code = await backend.showPairingCode(pairing.id);
      if (!mounted || asked != _asked || !_waiting) return;
      setState(() {
        if (_code?.code != code.code) _copied = false;
        _code = code;
        _error = null;
      });
    } on RequestFailure catch (failure) {
      // No longer waiting: its new state is on its way.
      if (failure.code == ErrorCode.ERROR_CODE_NOT_FOUND) return;
      if (mounted && asked == _asked) {
        setState(() => _error = failure.message);
      }
    }
  }

  Future<void> _copy() async {
    final code = _code;
    if (code == null) return;
    await Clipboard.setData(ClipboardData(text: code.code));
    if (mounted) setState(() => _copied = true);
  }

  /// [rethrowing] for focus mode's keys: refused, it throws too.
  Future<void> _decide(
    Future<void> Function(Backend backend) send, {
    bool rethrowing = false,
  }) async {
    final backend = _backend;
    if (_deciding || backend == null) return;
    setState(() {
      _deciding = true;
      _error = null;
    });
    try {
      await send(backend);
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _error = failure.message;
          // A wrong number: typed again from the start.
          _number.clear();
        });
      }
      if (rethrowing) rethrow;
    } finally {
      if (mounted) setState(() => _deciding = false);
    }
  }

  /// The device asking, once it used the code.
  PendingDevice? _asking;

  /// For focus mode's keys: while it waits, Cancel; once the device
  /// asks, Allow only with its number typed (never a quick yes, FS14), and
  /// Don't allow.
  @override
  CardAnswer? answerNow() {
    if (approvesElsewhere) return null;
    final key = 'agent:${pairing.agentId}/pairing/${pairing.id}';
    if (_waiting) {
      return CardAnswer(
        key: key,
        docked: false,
        yes: '',
        no: 'Cancel',
        busy: _deciding,
        error: _error,
        onNo: _deciding
            ? null
            : (_) => _decide(
                (backend) => backend.cancelPairing(pairing.deviceId),
                rethrowing: true,
              ),
      );
    }
    if (pairing.state != DevicePairingState.DEVICE_PAIRING_STATE_ASKING) {
      return null;
    }
    final asking = _asking;
    final ready = !_deciding && asking != null && isDeviceNumber(_number.text);
    return CardAnswer(
      key: key,
      docked: false,
      yes: 'Allow',
      no: "Don't allow",
      busy: _deciding,
      error: _error,
      onYes: ready
          ? () => _decide(
              (backend) => backend.approveDevice(asking.deviceId, _number.text),
              rethrowing: true,
            )
          : null,
      onNo: _deciding || asking == null
          ? null
          : (_) => _decide(
              (backend) => backend.denyDevice(asking.deviceId),
              rethrowing: true,
            ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final store = AppScope.of(context).workspace;
    return ListenableBuilder(
      listenable: Listenable.merge([store, _number]),
      builder: (context, _) {
        _asking = store.workspace.remote.pendingDevices
            .where((device) => device.deviceId == pairing.deviceId)
            .firstOrNull;
        publishAnswer();
        return _card(context, store.agent(pairing.agentId), _asking);
      },
    );
  }

  Widget _card(BuildContext context, Agent? agent, PendingDevice? asking) {
    final palette = Palette.of(context);
    final color = agentColor(agent?.color ?? 'slate');
    final name = agent?.name ?? pairing.agentId;
    final claktory = claktoryName(AppScope.of(context));
    final machine = claktory == thisMacName ? 'this computer' : claktory;
    final device = pairing.name.isEmpty ? 'the device' : pairing.name;
    final open =
        _waiting ||
        pairing.state == DevicePairingState.DEVICE_PAIRING_STATE_ASKING;
    return Container(
      padding: const EdgeInsets.all(Space.l),
      decoration: BoxDecoration(
        color: color.withValues(alpha: 0.06),
        border: Border.all(color: color.withValues(alpha: open ? 0.55 : 0.25)),
        borderRadius: BorderRadius.circular(Radii.panel),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              if (agent != null && !pairing.fromCommandLine) ...[
                AgentCharacter(agent: agent, size: 20),
                const SizedBox(width: Space.xs + 2),
              ],
              Flexible(
                child: Text(
                  pairing.fromCommandLine
                      ? 'A command on $machine adds a device: ${pairing.name}'
                      : '$name adds a device: ${pairing.name}',
                  style: TextStyles.caption.copyWith(
                    color: color,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
            ],
          ),
          // Its agent only shows it: no one should take it for their own.
          if (pairing.fromCommandLine && open) ...[
            const SizedBox(height: Space.xs),
            Text(
              'An agent or a script on $machine asked for this, not you. '
              "Use this code only on a device you're adding yourself.",
              style: TextStyles.caption.copyWith(color: palette.text),
            ),
          ],
          const SizedBox(height: Space.m),
          // Neither the code nor Allow on Windows: a phone or Mac adds it
          // (approve_elsewhere.dart).
          if (open && approvesElsewhere)
            const ApproveElsewhere()
          else if (_waiting)
            ..._waitingParts(palette, device)
          else if (pairing.state ==
              DevicePairingState.DEVICE_PAIRING_STATE_ASKING)
            ..._askingParts(palette, device, asking)
          else
            _ended(palette, color, device),
        ],
      ),
    );
  }

  List<Widget> _waitingParts(Palette palette, String device) {
    final code = _code;
    final left = Duration(
      milliseconds:
          pairing.expiresMs.toInt() - pairingNow().millisecondsSinceEpoch,
    );
    final way = pairingWayOf(pairing.kind);
    // A computer can't scan: copying is what it takes.
    final copyFirst = way != PairingWay.scan;
    final copy = Button(
      label: _copied ? 'Copied' : 'Copy code',
      primary: copyFirst,
      onPressed: code == null ? null : _copy,
    );
    final cancel = Button(
      label: 'Cancel',
      onPressed: _deciding
          ? null
          : () => _decide((backend) => backend.cancelPairing(pairing.deviceId)),
    );
    return [
      PairingInstructions(
        code: code?.code,
        link: code?.link ?? '',
        device: device,
        way: way,
        qrSize: _qrSize,
      ),
      const SizedBox(height: Space.xs),
      Text(
        _error ??
            'This code works only for $device. It expires in '
                '${countdown(left)}.',
        style: TextStyles.caption.copyWith(
          color: _error == null ? palette.textFaint : palette.danger,
        ),
      ),
      const SizedBox(height: Space.l),
      Row(
        mainAxisAlignment: MainAxisAlignment.end,
        children: copyFirst
            ? [cancel, const SizedBox(width: Space.s), copy]
            : [copy, const SizedBox(width: Space.s), cancel],
      ),
    ];
  }

  List<Widget> _askingParts(
    Palette palette,
    String device,
    PendingDevice? asking,
  ) {
    final ready = !_deciding && asking != null && isDeviceNumber(_number.text);
    void allow() => _decide(
      (backend) => backend.approveDevice(asking!.deviceId, _number.text),
    );
    return [
      // Typed off its screen, never shown here: only someone
      // who can see the device lets it in.
      Text(
        '$device used the code. To allow it, type the number its screen '
        'shows.',
        style: TextStyles.body.copyWith(color: palette.textMuted),
      ),
      const SizedBox(height: Space.m),
      Align(
        alignment: AlignmentDirectional.centerStart,
        child: SizedBox(
          width: DeviceNumberField.widthFor(context, least: 120),
          child: DeviceNumberField(
            controller: _number,
            onSubmitted: (_) {
              if (ready) allow();
            },
          ),
        ),
      ),
      const SizedBox(height: Space.l),
      Row(
        children: [
          Expanded(
            child: Text(
              _error ?? '',
              style: TextStyles.caption.copyWith(color: palette.danger),
            ),
          ),
          const SizedBox(width: Space.s),
          Button(
            label: "Don't allow",
            onPressed: _deciding || asking == null
                ? null
                : () =>
                      _decide((backend) => backend.denyDevice(asking.deviceId)),
          ),
          const SizedBox(width: Space.s),
          Button(
            label: 'Allow',
            primary: true,
            onPressed: ready ? allow : null,
          ),
        ],
      ),
    ];
  }

  /// How it ended, and when.
  Widget _ended(Palette palette, Color color, String device) {
    final (text, byPerson) = switch (pairing.state) {
      DevicePairingState.DEVICE_PAIRING_STATE_ADDED => (
        '$device was added.',
        true,
      ),
      DevicePairingState.DEVICE_PAIRING_STATE_DENIED => (
        "You didn't allow $device.",
        true,
      ),
      DevicePairingState.DEVICE_PAIRING_STATE_CANCELLED => (
        'Cancelled.',
        false,
      ),
      DevicePairingState.DEVICE_PAIRING_STATE_EXPIRED => (
        'The code expired before $device was added.',
        false,
      ),
      _ => ('', false),
    };
    final added =
        pairing.state == DevicePairingState.DEVICE_PAIRING_STATE_ADDED;
    final ended = pairing.endedMs.toInt();
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (byPerson) ...[
          const PersonAvatar(size: 16),
          const SizedBox(width: Space.xs + 2),
        ],
        Flexible(
          child: Text.rich(
            TextSpan(
              children: [
                TextSpan(
                  text: text,
                  style: TextStyle(
                    color: added ? color : palette.textMuted,
                    fontWeight: FontWeight.w500,
                  ),
                ),
                if (ended > 0)
                  TextSpan(
                    text:
                        ' · ${logTime(DateTime.fromMillisecondsSinceEpoch(ended))}',
                    style: TextStyle(color: palette.textFaint),
                  ),
              ],
            ),
            style: TextStyles.caption,
          ),
        ),
      ],
    );
  }
}

/// The QR code's side on the card: smaller than Add a device's, still easy
/// to scan from a phone held to the screen.
const _qrSize = 200.0;

/// The time the countdown counts from; tests set it.
@visibleForTesting
DateTime Function() pairingNow = DateTime.now;

/// [left] as minutes and seconds, "9:42"; never below "0:00".
String countdown(Duration left) {
  final seconds = left.isNegative ? 0 : (left.inMilliseconds / 1000).ceil();
  return '${seconds ~/ 60}:${(seconds % 60).toString().padLeft(2, '0')}';
}
