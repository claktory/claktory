import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:url_launcher/url_launcher.dart' show launchUrl;

import 'android/device_identity.dart';
import 'approve_elsewhere.dart';
import 'backend.dart';
import 'claktory_identity.dart' show claktoryName;
import 'connections.dart';
import 'controls.dart';
import 'settings_shell.dart' show SettingAnchor;
import 'devices_more.dart' show ClaktoryKeyRow, LookupRow;
import 'device_activity.dart' show deviceActivityAvailable, openDeviceActivity;
import 'forms.dart';
import 'identity.dart';
import 'links.dart'
    show PairingCheck, pairingCheckTitle, pairingFingerprint, pairingOnAccount;
import 'pairing.dart' show DeviceNumberField, decideDevice, isDeviceNumber;
import 'pasted_code.dart';
import 'mobile/device.dart' show deviceCapabilities;
import 'mobile/drawer.dart' show largeText;
import 'mobile/local_network.dart' show connectNewClaktory;
import 'mobile/metrics.dart' show Metrics, TypeScale;
import 'org/enroll.dart' show LinkFailure, orgLinkFrom;
import 'org/join_view.dart' show OrgJoin;
import 'mobile/input.dart' show InputKind;
import 'org_managed.dart';
import 'mobile/lines.dart' show ActionLine, ControlsLine;
import 'protocol/factory/v1/factory.pb.dart';
import 'phone.dart' show pairingProblem;
import 'pipes.dart' show backendOnMac;
import 'rail.dart' show ClaktoriesScope;
import 'scan_code.dart';
import 'scope.dart';
import 'tunnel_client.dart';
import 'settings_view.dart';
import 'setup.dart' show downloadMacUrl, thisComputer;
import 'usage.dart';
import 'tell_rivet.dart';
import 'visible_codes.dart' show nameInText;
import 'your_claktories.dart'
    show YourClaktories, deadlineDay, showConfirmSignIn;

/// Settings → Devices: the devices that can show this Claktory, and adding
/// one. Any device showing it may add and remove devices: one already
/// added has full control. Adding one turns on access from other devices;
/// the backend turns it off again after the last is removed.
class DevicesSettings extends StatefulWidget {
  const DevicesSettings({super.key, required this.workspace});

  final Workspace workspace;

  @override
  State<DevicesSettings> createState() => _DevicesSettingsState();
}

class _DevicesSettingsState extends State<DevicesSettings>
    with SettingRequests {
  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final remote = widget.workspace.remote;
    final now = DateTime.now();
    // An organization adds and removes this Claktory's devices: they show,
    // and their Add and Remove don't work here.
    final managed = orgManages(widget.workspace, OrgManaged.devices);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (backend.target case final target? when target.tunnelled) ...[
          SettingRow(
            label: 'This device',
            child: ValueListenableBuilder(
              valueListenable: backend.tunnel,
              builder: (context, status, _) => TunnelLine(
                status: status ?? idleTunnel,
                machine: target.label,
              ),
            ),
          ),
          const SizedBox(height: Space.m),
        ],
        if (remote.error.isNotEmpty) ...[
          ErrorLine(
            remote.error,
            about: 'Settings → Devices has an error.',
            style: TypeScale.of(context).body.copyWith(color: palette.danger),
          ),
          const SizedBox(height: Space.s),
        ],
        if (remote.devices.isEmpty)
          Text(
            'No devices yet.',
            style: TypeScale.of(context).body
                .copyWith(color: palette.textFaint),
          ),
        for (final device in remote.devices)
          SettingAnchor(
            key: ValueKey(device.id),
            id: 'device:${device.id}',
            child: _DeviceRow(
              device: device,
              thisDevice: device.id == backend.deviceId,
              machine: remote.machine,
              now: now,
              managed: managed,
            ),
          ),
        failureLine(palette),
        const SizedBox(height: Space.m),
        if (managed) ...[
          OrgManagedNote(
            workspace: widget.workspace,
            text:
                '${orgSubject(widget.workspace)} adds and removes devices '
                'here.',
          ),
          const SizedBox(height: Space.s),
        ],
        // A device joins through a phone or Mac (approve_elsewhere.dart).
        if (approvesElsewhere) ...[
          const SettingAnchor(
            id: 'add-device',
            child: ApproveElsewhere(text: addDeviceElsewhereText),
          ),
          if (deviceActivityAvailable(widget.workspace))
            Align(
              alignment: Alignment.centerLeft,
              child: Button(
                label: 'All activity',
                onPressed: () => openDeviceActivity(context),
              ),
            ),
        ] else
          SettingAnchor(
            id: 'add-device',
            child: Align(
              alignment: Alignment.centerLeft,
              child: Wrap(
                spacing: Space.s,
                runSpacing: Space.s,
                children: [
                  Button(
                    label: 'Add a device…',
                    onPressed: managed
                        ? null
                        : () => showModal(
                            context,
                            (context, close) => PairDeviceForm(close: close),
                          ),
                  ),
                  if (deviceActivityAvailable(widget.workspace))
                    Button(
                      label: 'All activity',
                      onPressed: () => openDeviceActivity(context),
                    ),
                ],
              ),
            ),
          ),
        // macOS 15 asks before letting the backend take connections from
        // this network; denied, devices at home go through a relay.
        if (backendOnMac(widget.workspace)) ...[
          const SizedBox(height: Space.m),
          Text(
            localNetworkNote(
              backend.target == null
                  ? 'this Mac'
                  : remote.machine.isEmpty
                  ? "this Claktory's Mac"
                  : remote.machine,
            ),
            style: TypeScale.of(context).caption
                .copyWith(color: palette.textMuted),
          ),
        ],
        // Least used, last: which Claktory this is, and where devices look
        // it up.
        if (remote.endpointId.isNotEmpty) const SizedBox(height: Space.l),
        SettingAnchor(
          id: 'claktory-key',
          child: ClaktoryKeyRow(workspace: widget.workspace),
        ),
        const SizedBox(height: Space.l),
        SettingAnchor(
          id: 'lookup',
          child: LookupRow(workspace: widget.workspace),
        ),
      ],
    );
  }
}

/// Settings → Devices on a Claktory that runs on a Mac: what lets devices on
/// the same network connect straight to it.
String localNetworkNote(String mac) =>
    'To let your phone, iPad and other computers on this network connect '
    'faster, turn on Claktory Agents in System Settings → Privacy & '
    'Security → Local Network on $mac.';

/// A device that can show this Claktory: its name, whether it's this one,
/// when it last connected and was added, and Remove.
class _DeviceRow extends StatefulWidget {
  const _DeviceRow({
    required this.device,
    required this.thisDevice,
    required this.machine,
    required this.now,
    required this.managed,
  });

  final PairedDevice device;

  /// The device this app runs on.
  final bool thisDevice;

  /// The machine this Factory runs on.
  final String machine;
  final DateTime now;

  /// Its organization removes it, not this Claktory ([OrgManaged.devices]).
  final bool managed;

  @override
  State<_DeviceRow> createState() => _DeviceRowState();
}

class _DeviceRowState extends State<_DeviceRow> with SettingRequests {
  void _unpair() => removeDevice(
    context,
    widget.device.id,
    thisDevice: widget.thisDevice,
    machine: widget.machine,
    run: run,
  );

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final device = widget.device;
    final seen = device.connected
        ? 'Connected now'
        : device.lastSeenMs == 0
        ? 'Never connected'
        : 'Last connected ${formatAge(device.lastSeenMs.toInt(), widget.now)}';
    final details = [seen, deviceAdded(device, widget.now)].join(' · ');
    // Not shown to be the owner's yet: by when it has to be, or that it's
    // past that and turned away. Before it connected with an app that can
    // confirm, it isn't asked to.
    final confirmBy = device.confirmed || device.confirmByMs == 0
        ? null
        : DateTime.fromMillisecondsSinceEpoch(device.confirmByMs.toInt());
    final late = confirmBy != null && !confirmBy.isAfter(widget.now);
    // On a phone two buttons don't fit beside the words: they go under them,
    // as they do on any device at large text sizes (an iPad's left the words
    // a sliver).
    final stacked =
        largeText(context) || (isPhoneLayout(context) && confirmBy != null);
    final actions = [
      // Confirming a device is the owner's, this one too, is an approval
      // made on a phone or Mac (ConfirmDevice; approve_elsewhere.dart).
      if (confirmBy != null && !approvesElsewhere)
        Button(
          label: widget.thisDevice ? 'Confirm…' : "Confirm it's yours",
          onPressed: widget.thisDevice
              ? () => showConfirmSignIn(
                  context,
                  claktoryName(AppScope.of(context)),
                )
              : () => run(() => AppScope.of(context).confirmDevice(device.id)),
        ),
      if (deviceActivityAvailable(AppScope.of(context).workspace.workspace))
        Button(
          label: 'Activity',
          semanticLabel: '${device.name} activity',
          onPressed: () => openDeviceActivity(context, device: device.id),
        ),
      // On Windows, another device only, with an alert on every device
      // (approve_elsewhere.dart): a lost one would otherwise keep a phone
      // from joining as the first device.
      if (!approvesElsewhere || !widget.thisDevice)
        Button(
          label: 'Remove',
          semanticLabel: 'Remove ${device.name}',
          onPressed: widget.managed ? null : _unpair,
        ),
    ];
    // One item to a screen reader, its words read together and its buttons
    // inside it.
    return Semantics(
      container: true,
      explicitChildNodes: true,
      child: Container(
        padding: const EdgeInsets.symmetric(vertical: Space.s),
        decoration: BoxDecoration(
          border: Border(bottom: BorderSide(color: palette.hairline)),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                SizedBox(
                  width: Space.l,
                  child: Align(
                    alignment: Alignment.centerLeft,
                    // Connected now: the live signal dot.
                    child: Dot(
                      color: device.connected
                          ? palette.signal
                          : palette.textFaint,
                    ),
                  ),
                ),
                Expanded(
                  child: MergeSemantics(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text.rich(
                          TextSpan(
                            children: [
                              TextSpan(
                                text: device.name,
                                style: TypeScale.of(context).label
                                    .copyWith(color: palette.text),
                              ),
                              if (widget.thisDevice)
                                TextSpan(
                                  text: '  This device',
                                  style: TypeScale.of(context).caption
                                      .copyWith(color: palette.textMuted),
                                ),
                            ],
                          ),
                        ),
                        const SizedBox(height: 2),
                        Text(
                          details,
                          style: TypeScale.of(context).caption.copyWith(
                            color: device.connected
                                ? palette.textMuted
                                : palette.textFaint,
                          ),
                        ),
                        if (confirmBy != null)
                          Text(
                            late
                                ? "Not confirmed: it can't connect until it's "
                                      'confirmed'
                                : 'Not confirmed yet · confirm by '
                                      '${deadlineDay(confirmBy, widget.now)}',
                            style: TypeScale.of(context).caption.copyWith(
                              color: late ? palette.danger : palette.textMuted,
                            ),
                          ),
                      ],
                    ),
                  ),
                ),
                if (!stacked)
                  for (final (i, action) in actions.indexed) ...[
                    SizedBox(width: i == 0 ? Space.m : Space.s),
                    action,
                  ],
              ],
            ),
            // At large text sizes the buttons go under the words.
            if (stacked)
              Padding(
                padding: const EdgeInsets.only(left: Space.l, top: Space.s),
                child: Wrap(
                  spacing: Space.s,
                  runSpacing: Space.s,
                  children: actions,
                ),
              ),
            failureLine(palette),
          ],
        ),
      ),
    );
  }
}

/// Removes the paired device [id], as Settings → Devices' Remove does:
/// at once, or, for [thisDevice], which it cuts off, once the person says
/// so. [run] sends it and says why, should it fail.
void removeDevice(
  BuildContext context,
  String id, {
  required bool thisDevice,
  required String machine,
  required Future<void> Function(Future<void> Function() request) run,
}) {
  final backend = AppScope.of(context);
  void unpair() => unawaited(run(() => backend.unpairDevice(id)));
  if (!thisDevice) return unpair();
  // Unpairing the device in hand cuts this app off at once.
  final where = machine.isEmpty ? 'this Claktory' : machine;
  showModal(
    context,
    (context, close) => FormFrame(
      title: 'Remove this device?',
      body:
          'This app disconnects from $where right away. To use it '
          'again, add it again on $where.',
      fields: const [],
      error: null,
      submitLabel: 'Remove',
      onSubmit: () {
        close();
        unpair();
      },
      onCancel: close,
    ),
  );
}

/// How [device] came to be on this Claktory, for its details: "Allowed
/// yesterday from Matt's iPhone" when another device let it in (its name
/// then, as that device named itself, kept from turning the words around
/// it), else "Added 2 Oct".
String deviceAdded(PairedDevice device, DateTime now) {
  if (device.allowedBy == 'device' && device.allowedByName.isNotEmpty) {
    final ms = device.allowedMs > 0 ? device.allowedMs : device.pairedMs;
    return 'Allowed ${pairedOn(ms.toInt(), now)} from '
        '${nameInText(device.allowedByName)}';
  }
  return 'Added ${pairedOn(device.pairedMs.toInt(), now)}';
}

/// When a device was added: "today", "yesterday", "12 Nov".
String pairedOn(int ms, DateTime now) {
  final day = DateTime.fromMillisecondsSinceEpoch(ms);
  final today = DateTime(now.year, now.month, now.day);
  final date = DateTime(day.year, day.month, day.day);
  if (date == today) return 'today';
  if (date == DateTime(today.year, today.month, today.day - 1)) {
    return 'yesterday';
  }
  const months = [
    'Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', //
    'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec',
  ];
  final label = '${date.day} ${months[date.month - 1]}';
  return date.year == now.year ? label : '$label ${date.year}';
}

/// Adds a device: its name, then its code, shown this once.
class PairDeviceForm extends StatefulWidget {
  const PairDeviceForm({super.key, required this.close});

  final VoidCallback close;

  @override
  State<PairDeviceForm> createState() => _PairDeviceFormState();
}

class _PairDeviceFormState extends State<PairDeviceForm> {
  final _name = TextEditingController();

  /// The number typed off the device's screen to allow it.
  final _number = TextEditingController();

  /// What the device is, as the person says: a phone or tablet scans its
  /// code, a computer pastes it.
  var _kind = DeviceKind.DEVICE_KIND_PHONE;
  var _submitting = false;

  /// The connection dropped while the code was asked for: waiting for it.
  var _reconnecting = false;
  String? _error;
  PairingCode? _code;

  /// The device was let in: nothing to cancel as the form closes.
  var _allowed = false;

  /// Allow or Don't allow is on its way.
  var _deciding = false;

  late final Backend _backend = AppScope.of(context);

  @override
  void dispose() {
    _name.dispose();
    _number.dispose();
    // A code lasts only while it's shown: closing ends it, unless it let
    // its device in (then this does nothing).
    final code = _code;
    if (code != null && !_allowed) {
      fireAndLog(_backend.cancelPairing(code.deviceId));
    }
    super.dispose();
  }

  Future<void> _decide(PendingDevice device, {required bool allow}) async {
    setState(() {
      _deciding = true;
      _error = null;
    });
    final error = await decideDevice(
      _backend,
      device,
      allow: allow,
      number: _number.text,
      // The device the person just named.
      stoppedWaiting:
          '${nameInText(device.name)} stopped waiting. To add it, make a new '
          'code.',
    );
    if (error == null) {
      if (allow) _allowed = true;
      widget.close();
      return;
    }
    if (!mounted) return;
    setState(() {
      _deciding = false;
      _error = error;
      _number.clear();
    });
  }

  @override
  Widget build(BuildContext context) {
    // Never a code or a device's number here (approve_elsewhere.dart).
    if (approvesElsewhere) {
      return FormFrame(
        title: 'Add a device',
        body: addDeviceElsewhereText,
        fields: const [],
        error: null,
        submitLabel: 'Close',
        onSubmit: widget.close,
        onCancel: widget.close,
      );
    }
    final code = _code;
    if (code != null) {
      return ListenableBuilder(
        listenable: Listenable.merge([_backend.workspace, _number]),
        builder: (context, _) {
          final remote = _backend.workspace.workspace.remote;
          final waiting = remote.pendingDevices
              .where((device) => device.deviceId == code.deviceId)
              .firstOrNull;
          // The device used the code: let it in, or not.
          if (waiting != null || _deciding || _error != null) {
            final device = waiting ?? PendingDevice(name: _name.text.trim());
            final ready =
                waiting != null && !_deciding && isDeviceNumber(_number.text);
            return FormFrame(
              // The name the device gave itself: what reorders text shows
              // by its code (proseCodes).
              title: 'Allow ${nameInText(device.name)} to connect?',
              // Typed off its screen, never shown here: only
              // someone who can see the device lets it in.
              body: 'To allow it, type the number its screen shows.',
              error: _error,
              fields: [
                Field(
                  label: 'Number on its screen',
                  child: DeviceNumberField(
                    controller: _number,
                    autofocus: true,
                    onSubmitted: (_) {
                      if (ready) _decide(waiting, allow: true);
                    },
                  ),
                ),
              ],
              submitLabel: 'Allow',
              onSubmit: ready ? () => _decide(waiting, allow: true) : null,
              cancelLabel: waiting == null ? 'Close' : "Don't allow",
              onCancel: waiting == null || _deciding
                  ? widget.close
                  : () => _decide(waiting, allow: false),
            );
          }
          return PairingCodeView(
            code: code.code,
            link: code.link,
            device: _name.text.trim(),
            way: pairingWayOf(_kind),
            close: widget.close,
          );
        },
      );
    }
    return ListenableBuilder(
      listenable: _name,
      builder: (context, _) {
        final ready = !_submitting && _name.text.trim().isNotEmpty;
        return FormFrame(
          title: 'Add a device',
          body: _reconnecting
              ? 'Preparing the code… This takes a few seconds the first '
                    'time.'
              : null,
          error: _error,
          submitLabel: 'Show code',
          onSubmit: ready ? _add : null,
          onCancel: widget.close,
          fields: [
            Field(
              label: 'Device',
              child: Select<DeviceKind>(
                title: 'Device',
                value: _kind,
                options: const [
                  SelectOption(DeviceKind.DEVICE_KIND_PHONE, 'Phone or tablet'),
                  SelectOption(DeviceKind.DEVICE_KIND_DESKTOP, 'Computer'),
                ],
                onChanged: (kind) => setState(() => _kind = kind),
              ),
            ),
            Field(
              label: 'Name',
              child: TextField(
                controller: _name,
                placeholder: _kind == DeviceKind.DEVICE_KIND_PHONE
                    ? 'iPhone'
                    : 'MacBook',
                kind: InputKind.text,
                autofocus: true,
                onSubmitted: (_) {
                  if (ready) _add();
                },
              ),
            ),
          ],
        );
      },
    );
  }

  Future<void> _add() async {
    final name = _name.text.trim();
    if (name.isEmpty || _submitting) return;
    setState(() {
      _submitting = true;
      _error = null;
    });
    final backend = AppScope.of(context);
    final started = DateTime.now().millisecondsSinceEpoch;
    try {
      // A code waiting to be used is what lets the device in: the backend
      // turns remote access on by itself.
      PairingCode code;
      try {
        code = await backend.createPairing(name, '');
      } on RequestFailure {
        if (backend.connected.value) rethrow;
        // The first device turns access from other devices on, which
        // restarts the tunnel this app reaches its own Claktory through:
        // the connection drops before the code arrives. Wait for it to
        // come back, take back the device the lost answer made, and ask
        // again.
        if (mounted) setState(() => _reconnecting = true);
        if (!await _reconnected(backend)) rethrow;
        for (final device in backend.workspace.workspace.remote.devices) {
          if (device.name == name &&
              device.lastSeenMs == 0 &&
              device.codeExpiresMs > 0 &&
              device.pairedMs.toInt() >= started - 5000) {
            await backend.unpairDevice(device.id);
          }
        }
        code = await backend.createPairing(name, '');
      }
      if (mounted) setState(() => _code = code);
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
    } finally {
      if (mounted) {
        setState(() {
          _submitting = false;
          _reconnecting = false;
        });
      }
    }
  }

  /// Waits up to [timeout] for [backend] to connect again and send its
  /// state; false if it doesn't.
  static Future<bool> _reconnected(
    Backend backend, {
    Duration timeout = const Duration(seconds: 45),
  }) async {
    final done = Completer<bool>();
    void connected() {
      if (backend.connected.value && !done.isCompleted) done.complete(true);
    }

    backend.connected.addListener(connected);
    final timer = Timer(timeout, () {
      if (!done.isCompleted) done.complete(false);
    });
    connected();
    final ok = await done.future;
    backend.connected.removeListener(connected);
    timer.cancel();
    if (!ok) return false;
    // Its state follows its welcome: wait for it, briefly.
    final state = Completer<void>();
    void received() {
      if (!state.isCompleted) state.complete();
    }

    backend.workspace.addListener(received);
    await state.future.timeout(const Duration(seconds: 3), onTimeout: () {});
    backend.workspace.removeListener(received);
    return backend.connected.value;
  }
}

/// How a new device takes its code: a phone or tablet scans it with its
/// camera; a computer can't, so its code is copied and pasted there.
enum PairingWay {
  /// A phone or tablet: the QR code first, Copy code too.
  scan,

  /// A computer: Copy code first; the QR code only when asked for.
  paste,

  /// Not said (an agent's card that gave no kind): Copy code first, the
  /// QR code under it for a phone or tablet.
  either,
}

/// The way a [kind] of device takes its code.
PairingWay pairingWayOf(DeviceKind kind) => switch (kind) {
  DeviceKind.DEVICE_KIND_PHONE ||
  DeviceKind.DEVICE_KIND_TABLET => PairingWay.scan,
  DeviceKind.DEVICE_KIND_DESKTOP ||
  DeviceKind.DEVICE_KIND_LAPTOP => PairingWay.paste,
  _ => PairingWay.either,
};

/// What a pairing code's QR code holds: its [link]
/// (PairingCode.link), which a phone's camera opens in Claktory or its
/// store, when it's exactly [code] as a link; else [code] itself.
String pairingQrText(String code, String link) =>
    link.isNotEmpty && pairLinkCode(link) == code ? link : code;

/// What to do with a new device's code, the [way] its device takes it:
/// what to do on [device], and the QR code where it helps. [code] is null
/// until it arrives (its room is kept); its QR code holds [link] when it
/// has one ([pairingQrText]).
class PairingInstructions extends StatefulWidget {
  const PairingInstructions({
    super.key,
    required this.code,
    this.link = '',
    required this.device,
    required this.way,
    required this.qrSize,
  });

  final String? code;
  final String link;
  final String device;
  final PairingWay way;
  final double qrSize;

  @override
  State<PairingInstructions> createState() => _PairingInstructionsState();
}

class _PairingInstructionsState extends State<PairingInstructions> {
  /// A computer's QR code, shown once asked for.
  var _qrShown = false;

  @override
  Widget build(BuildContext context) {
    if (approvesElsewhere) {
      return const ApproveElsewhere(text: codeElsewhereText);
    }
    final palette = Palette.of(context);
    final body = TypeScale.of(context).body.copyWith(color: palette.textMuted);
    final device = widget.device;
    final code = widget.code;
    final target = code == null ? null : parsePairingCode(code);
    // What the other device shows before it connects, to compare.
    Widget its(TextAlign align) => Text.rich(
      TextSpan(
        children: [
          const TextSpan(text: 'Its code: '),
          TextSpan(
            text: pairingFingerprint(target!),
            style: TextStyle(fontFamily: TextStyles.mono, color: palette.text),
          ),
        ],
      ),
      textAlign: align,
      style: TypeScale.of(context).caption.copyWith(color: palette.textMuted),
    );
    final qr = Column(
      children: [
        Center(
          child: code == null
              ? SizedBox.square(dimension: widget.qrSize)
              : QrCode(
                  key: ValueKey(code),
                  text: pairingQrText(code, widget.link),
                  size: widget.qrSize,
                ),
        ),
        if (target != null) ...[
          const SizedBox(height: Space.s),
          its(TextAlign.center),
        ],
      ],
    );
    final paste = Text(
      'In Claktory on $device, click Add a Claktory and paste this code.',
      style: body,
    );
    // Where to get the app first: a Camera can't open the code
    // without it, and the code runs out meanwhile.
    final getApp = Padding(
      padding: const EdgeInsets.only(top: Space.s),
      child: GetTheApp(computer: widget.way == PairingWay.paste),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: switch (widget.way) {
        PairingWay.scan => [
          Text('Open Claktory on $device and scan this code.', style: body),
          getApp,
          const SizedBox(height: Space.l),
          qr,
          const SizedBox(height: Space.l),
          Text('Or copy the code and paste it on $device.', style: body),
        ],
        PairingWay.paste => [
          paste,
          if (!_qrShown && target != null) ...[
            const SizedBox(height: Space.xs),
            its(TextAlign.start),
          ],
          getApp,
          if (_qrShown) ...[
            const SizedBox(height: Space.l),
            qr,
          ] else ...[
            const SizedBox(height: Space.s),
            Align(
              alignment: AlignmentDirectional.centerStart,
              child: Button(
                label: 'Show QR code',
                onPressed: () => setState(() => _qrShown = true),
              ),
            ),
          ],
        ],
        PairingWay.either => [
          paste,
          getApp,
          const SizedBox(height: Space.l),
          qr,
          const SizedBox(height: Space.l),
          Text(
            'On a phone or tablet, open Claktory and scan it instead.',
            style: body,
          ),
        ],
      },
    );
  }
}

/// Where the iPhone and iPad app is: TestFlight now, the App Store once
/// it's there (a redirect Pericolo keeps, so no app release is needed).
final iosAppUrl = Uri.parse('https://claktory.com/ios');

/// Where the Android app is: its download page now, Google Play later.
final androidAppUrl = Uri.parse('https://claktory.com/android');

/// Opens an app's page; tests replace it.
Future<bool> Function(Uri url) openAppPage = launchUrl;

/// "Don't have the app?", with where to get it: for iPhone and
/// iPad, and Android, or for a Mac when the new device is a [computer].
class GetTheApp extends StatelessWidget {
  const GetTheApp({super.key, this.computer = false});

  final bool computer;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    Widget link(String label, Uri url) =>
        Button(label: label, onPressed: () => unawaited(openAppPage(url)));
    return ActionLine(
      lead: Text(
        "Don't have the app?",
        style: TypeScale.of(context).body.copyWith(color: palette.textMuted),
      ),
      action: ControlsLine(
        gap: Space.xs,
        children: computer
            ? [link('Get it for Mac', downloadMacUrl)]
            : [
                link('iPhone and iPad', iosAppUrl),
                link('Android', androidAppUrl),
              ],
      ),
    );
  }
}

/// A new device's pairing code, shown only this once, since it holds the
/// device's key: what to do with it on the device, the way it takes it
/// ([PairingInstructions]), and Copy code, first for a computer.
class PairingCodeView extends StatefulWidget {
  const PairingCodeView({
    super.key,
    required this.code,
    this.link = '',
    required this.device,
    this.way = PairingWay.scan,
    required this.close,
  });

  /// What Copy code copies.
  final String code;

  /// The same code as a link, for its QR code (PairingCode.link).
  final String link;

  /// The device it's for, e.g. "Laptop".
  final String device;

  /// How the device takes the code.
  final PairingWay way;
  final VoidCallback close;

  @override
  State<PairingCodeView> createState() => _PairingCodeViewState();
}

class _PairingCodeViewState extends State<PairingCodeView> {
  var _copied = false;

  Future<void> _copy() async {
    await Clipboard.setData(ClipboardData(text: widget.code));
    if (mounted) setState(() => _copied = true);
  }

  @override
  Widget build(BuildContext context) {
    if (approvesElsewhere) {
      return const ApproveElsewhere(text: codeElsewhereText);
    }
    final palette = Palette.of(context);
    final device = widget.device.isEmpty ? 'the device' : widget.device;
    // A computer can't scan: copying is what it takes.
    final copyFirst = widget.way != PairingWay.scan;
    final copy = Button(
      label: 'Copy code',
      primary: copyFirst,
      onPressed: _copy,
    );
    // Closing ends the code: it lasts only while it's shown.
    final cancel = Button(label: 'Cancel', onPressed: widget.close);
    final copied = Text(
      'Copied',
      style: TypeScale.of(context).caption.copyWith(color: palette.textMuted),
    );
    return CallbackShortcuts(
      // Escape closes it, as every form; Enter doesn't, since closing ends
      // the code.
      bindings: {
        const SingleActivator(LogicalKeyboardKey.escape): widget.close,
      },
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            'Connect $device',
            style: TypeScale.of(context).emphasis.copyWith(color: palette.text),
          ),
          const SizedBox(height: Space.s),
          PairingInstructions(
            code: widget.code,
            link: widget.link,
            device: device,
            way: widget.way,
            qrSize: 240,
          ),
          const SizedBox(height: Space.xs),
          Text(
            'This code works only for $device and is shown once.',
            style: TypeScale.of(context).caption
                .copyWith(color: palette.textFaint),
          ),
          const SizedBox(height: Space.xl),
          if (isPhoneLayout(context) && largeText(context))
            // No room for both side by side: each on a line of its own.
            Wrap(
              spacing: Space.s,
              runSpacing: Space.s,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [copy, cancel, if (_copied) copied],
            )
          else
            Row(
              children: [
                if (_copied) copied,
                const Spacer(),
                if (copyFirst) ...[
                  cancel,
                  const SizedBox(width: Space.s),
                  copy,
                ] else ...[
                  copy,
                  const SizedBox(width: Space.s),
                  cancel,
                ],
              ],
            ),
        ],
      ),
    );
  }
}

/// [text] as a QR code, dark modules on white with a quiet zone, drawn
/// from the modules the device makes; nothing where it can't make one.
class QrCode extends StatefulWidget {
  const QrCode({super.key, required this.text, required this.size});

  final String text;
  final double size;

  @override
  State<QrCode> createState() => _QrCodeState();
}

class _QrCodeState extends State<QrCode> {
  Future<QrModules?>? _modules;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    // Every QR code holds a code to let something in: none on Windows
    // (approve_elsewhere.dart).
    if (approvesElsewhere) return;
    _modules ??= AppScope.scope(context).connections.qrCode(widget.text);
  }

  @override
  Widget build(BuildContext context) => FutureBuilder<QrModules?>(
    future: _modules,
    builder: (context, snapshot) {
      final modules = snapshot.data;
      if (modules == null) return const SizedBox.shrink();
      return Semantics(
        image: true,
        label: 'QR code',
        child: CustomPaint(
          size: Size.square(widget.size),
          painter: _QrPainter(modules),
        ),
      );
    },
  );
}

class _QrPainter extends CustomPainter {
  _QrPainter(this.modules);

  final QrModules modules;

  @override
  void paint(Canvas canvas, Size size) {
    // White under it in either theme, with a four-module quiet zone, so
    // any camera reads it.
    const quiet = 4;
    // Whole pixels per module, so its edges are sharp; what's left over
    // goes around it.
    final across = modules.size + 2 * quiet;
    final cell = math.max(1.0, (size.width / across).floorToDouble());
    final inset = ((size.width - cell * across) / 2).floorToDouble();
    final rounded = RRect.fromRectAndRadius(
      Offset.zero & size,
      const Radius.circular(Radii.control),
    );
    canvas.drawRRect(rounded, Paint()..color = const Color(0xFFFFFFFF));
    final dark = Paint()..color = const Color(0xFF000000);
    final path = Path();
    for (var y = 0; y < modules.size; y++) {
      for (var x = 0; x < modules.size; x++) {
        if (!modules.at(x, y)) continue;
        path.addRect(
          Rect.fromLTWH(
            inset + (x + quiet) * cell,
            inset + (y + quiet) * cell,
            cell,
            cell,
          ),
        );
      }
    }
    canvas.drawPath(path, dark);
  }

  @override
  bool shouldRepaint(_QrPainter old) => old.modules != modules;
}

/// Add a Claktory: the Claktories on the
/// person's account first, each a row that asks in place, and a code one
/// quiet link away, never both at once. Opened from + at the rail's foot,
/// and at the code ([code]) wherever a new code is the way back. The
/// Claktories already here are the rail's, never listed here.
class FactoryChooser extends StatefulWidget implements ModalWidth {
  const FactoryChooser({
    super.key,
    required this.close,
    this.code = false,
    this.link = false,
    this.join,
    this.opened,
  });

  final VoidCallback close;

  /// A form dialog of at most 460.
  @override
  double get modalWidth => 460;

  /// Opens at "Use a code instead".
  final bool code;

  /// Opens at Join an organization, its link's field.
  final bool link;

  /// Opens on Join for this organization's link, looking it up, with no
  /// field and no Back: a link opened in the browser. One that answers no
  /// organization comes back to the link's field, saying so.
  final Uri? join;

  /// Told as it adds a Claktory, an organization's included, before it
  /// closes (first launch's step, which then ends).
  final VoidCallback? opened;

  @override
  State<FactoryChooser> createState() => _FactoryChooserState();
}

class _FactoryChooserState extends State<FactoryChooser> {
  final _code = TextEditingController();

  /// Whether Scan code shows beside the field: where there's a camera.
  var _canScan = false;

  /// With a code, rather than from the account: never on Windows, which
  /// adds only from the account (approve_elsewhere.dart).
  late var _withCode = widget.code && !approvesElsewhere;

  /// On an iPad, iPhone or Android device with a camera, a code is
  /// scanned first (Scan code is the primary); Paste code brings the
  /// field.
  var _pasting = false;

  /// A row of the account's asks "Connect to …?" in place: the foot's
  /// Cancel goes, so there's one on screen.
  var _asking = false;

  /// Every Claktory on the account is here already.
  var _nothingLeft = false;

  /// A code pasted or scanned, checked before it connects, and whether it's
  /// on the account as far as that's known; and one being looked up.
  (RemoteFactory, bool?)? _checking;
  var _lookingUp = false;

  /// Joining an organization from its link: the link's field, rather
  /// than the account's list.
  late var _withLink = widget.link || widget.join != null;

  /// An organization's link pasted, scanned or opened, being joined.
  late Uri? _joining = widget.join;

  /// Why the link in the field, as it reads, didn't answer.
  (String, LinkFailure)? _linkFailed;

  @override
  void initState() {
    super.initState();
    // A link opened elsewhere stays in the field, to say why if it
    // answers no organization.
    if (widget.join case final link?) _code.text = '$link';
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      if (!mounted) return;
      final can = await canOfferScan(context);
      if (mounted && can != _canScan) setState(() => _canScan = can);
    });
  }

  /// Scans the other Claktory's code, which then asks as a pasted one
  /// does.
  Future<void> _scan() async {
    final scanned = await scanCode(
      context,
      title: 'Scan code',
      check: (text) =>
          _orgLink(text) != null ? null : pairingProblem(text, scanned: true),
    );
    if (scanned == null || !mounted) return;
    _code.text = scanned;
    if (pastedPairingCode(scanned) case final target?) {
      await _check(target);
    } else if (_orgLink(scanned) case final link?) {
      _join(link);
    }
  }

  /// [text] as an organization's link, when it's no code of Claktory's.
  static Uri? _orgLink(String text) =>
      pastedPairingCode(text) == null && otherCode(text) == null
      ? orgLinkFrom(text)
      : null;

  void _join(Uri link) => setState(() {
    _linkFailed = null;
    _joining = link;
  });

  @override
  void dispose() {
    _code.dispose();
    super.dispose();
  }

  /// A code connects only once the person says so, as every way a code
  /// comes in does: the check, in this dialog, never a second one.
  Future<void> _check(RemoteFactory target) async {
    if (_lookingUp) return;
    setState(() => _lookingUp = true);
    final onAccount = await pairingOnAccount(context, target);
    if (!mounted) return;
    setState(() {
      _lookingUp = false;
      _checking = (target, onAccount);
    });
  }

  /// Connects to [target]: the first connection on an iPhone or iPad says
  /// why it asks for the local network first. The dialog closes after,
  /// so the sheet comes over it.
  Future<void> _connect(RemoteFactory target) async {
    final close = widget.close;
    final opened = widget.opened;
    await connectNewClaktory(context, target);
    opened?.call();
    close();
  }

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.scope(context);
    final connections = scope.connections;
    // This Mac's own Claktory, if it runs one (else it can be set up).
    final claktories = ClaktoriesScope.of(context);
    final hasLocalBackend =
        claktories?.localBackend ?? scope.backend.localBackend;
    final setUpHere = !hasLocalBackend && (claktories?.canChooseLocal ?? false)
        ? QuietLink(
            label: 'Set up Claktory on $thisComputer',
            onTap: () {
              widget.close();
              claktories!.setLocalBackend(true);
            },
          )
        : null;
    return ListenableBuilder(
      listenable: Listenable.merge([connections.account, _code]),
      builder: (context, _) {
        if (_joining case final link?) {
          return OrgJoin(
            link: link,
            close: widget.close,
            opened: widget.opened,
            // Opened by the link itself: Join alone, as the link asked.
            offersBack: link != widget.join,
            back: (failure) => setState(() {
              _joining = null;
              if (failure != null) _linkFailed = (_code.text.trim(), failure);
            }),
          );
        }
        final checking = _checking;
        if (checking != null) {
          final (target, onAccount) = checking;
          return AddClaktoryFrame(
            title: pairingCheckTitle,
            body: null,
            fields: [PairingCheck(target: target, onAccount: onAccount)],
            quiet: const [],
            cancelLabel: 'Back',
            onCancel: () => setState(() => _checking = null),
            primary: 'Connect',
            onPrimary: () => unawaited(_connect(target)),
          );
        }
        if (_withCode && !approvesElsewhere) return _codeForm(context);
        if (_withLink) return _linkForm(context);
        final account = connections.account;
        final codes = !approvesElsewhere;
        return AddClaktoryFrame(
          title: 'Add a Claktory',
          body: !account.signedIn
              ? null
              : _nothingLeft
              ? codes
                    ? 'All your Claktories are already here. To add one that '
                          "isn't on your account yet, use its code."
                    : 'All your Claktories are already here.'
              : 'On your account · ${account.email}',
          fields: [
            YourClaktories(
              hideConnected: true,
              // A Mac with its own Claktory is signed in through it, which
              // Settings → Account says.
              accountLine: !hasLocalBackend,
              onConnect: (target) => unawaited(_connect(target)),
              onAsking: (asking) => setState(() => _asking = asking),
              onNothingLeft: (nothing) =>
                  setState(() => _nothingLeft = nothing),
            ),
          ],
          quiet: [
            if (!_nothingLeft && codes)
              QuietLink(
                label: 'Use a code instead',
                onTap: () => setState(() => _withCode = true),
              ),
            QuietLink(
              label: 'Join an organization',
              onTap: () => setState(() => _withLink = true),
            ),
            ?setUpHere,
          ],
          onCancel: _asking ? null : widget.close,
          primary: _nothingLeft && codes ? 'Use a code' : null,
          onPrimary: () => setState(() => _withCode = true),
        );
      },
    );
  }

  /// An organization's link: a code pasted here says where codes go (on
  /// Windows, which takes none, that they're used elsewhere).
  Widget _linkForm(BuildContext context) {
    final pasted = _code.text.trim();
    final orgLink = _orgLink(pasted);
    final failed = switch (_linkFailed) {
      (final text, final failure) when text == pasted => failure,
      _ => null,
    };
    final unreachable = orgLink != null && (failed?.unreachable ?? false);
    // A Claktory's code pasted here connects as one, where codes are
    // taken.
    final pairing = approvesElsewhere ? null : pastedPairingCode(pasted);
    final canSubmit =
        pairing != null || (orgLink != null && (failed == null || unreachable));
    void submit() {
      if (!canSubmit) return;
      if (pairing != null) {
        unawaited(_check(pairing));
      } else if (orgLink != null) {
        _join(orgLink);
      }
    }

    const notLink = "That's not an organization's link.";
    final code = pastedPairingCode(pasted) != null || otherCode(pasted) != null;
    return AddClaktoryFrame(
      title: 'Join an organization',
      body: null,
      error: pasted.isEmpty || pairing != null
          ? null
          : orgLink == null
          ? (code && approvesElsewhere ? addClaktoryElsewhereText : notLink)
          : failed == null
          ? null
          : unreachable
          ? "Can't reach ${orgLink.host}. Check your connection and try again."
          : notLink,
      primary: unreachable ? 'Try again' : 'Continue',
      onPrimary: !canSubmit ? null : submit,
      onCancel: widget.close,
      quiet: [
        QuietLink(
          label: 'Sign in with your email instead',
          onTap: () => setState(() => _withLink = false),
        ),
      ],
      fields: [
        Field(
          label: 'Link',
          note: 'Paste the link your organization gave you.',
          child: TextField(
            controller: _code,
            placeholder: 'acme.claktory.com',
            semanticsLabel: 'Link',
            autocorrect: false,
            textCapitalization: TextCapitalization.none,
            autofocus: true,
            onSubmitted: (_) => submit(),
          ),
        ),
      ],
    );
  }

  Widget _codeForm(BuildContext context) {
    final useAccount = QuietLink(
      label: 'Use your account instead',
      onTap: () => setState(() => _withCode = false),
    );
    // A Mac with a camera offers Scan code beside the field instead.
    final scanFirst =
        _canScan &&
        (defaultTargetPlatform == TargetPlatform.iOS ||
            defaultTargetPlatform == TargetPlatform.android);
    if (scanFirst && !_pasting) {
      return AddClaktoryFrame(
        title: 'Add a Claktory with a code',
        body:
            "Scan the code from that Claktory's Settings → Devices, or paste "
            'the one factoryd pair prints on a server.',
        fields: [
          Align(
            alignment: AlignmentDirectional.centerStart,
            child: Button(
              label: 'Paste code',
              onPressed: () => setState(() => _pasting = true),
            ),
          ),
        ],
        quiet: [useAccount],
        onCancel: widget.close,
        primary: 'Scan code',
        onPrimary: _lookingUp ? null : () => unawaited(_scan()),
      );
    }
    final pasted = _code.text.trim();
    final target = pastedPairingCode(pasted);
    final orgLink = _orgLink(pasted);
    final failed = switch (_linkFailed) {
      (final text, final failure) when text == pasted => failure,
      _ => null,
    };
    final unreachable = orgLink != null && (failed?.unreachable ?? false);
    final canSubmit =
        target != null || (orgLink != null && (failed == null || unreachable));
    void submit() {
      if (target != null) {
        unawaited(_check(target));
      } else if (orgLink != null && canSubmit) {
        _join(orgLink);
      }
    }

    const notCodeOrLink =
        "That's not a Claktory code or an organization's link.";
    return AddClaktoryFrame(
      title: 'Add a Claktory with a code',
      body: null,
      error: pasted.isEmpty || target != null
          ? null
          : orgLink == null
          ? otherCodeProblem(
                  pasted,
                  device: thisDeviceKind,
                  // An iPhone's or iPad's Claktory is on a Mac, as the
                  // phone's pairing screen says.
                  where: defaultTargetPlatform == TargetPlatform.iOS
                      ? onMac
                      : whereItRuns,
                ) ??
                notCodeOrLink
          : failed == null
          ? null
          : unreachable
          ? "Can't reach ${orgLink.host}. Check your connection and try again."
          : notCodeOrLink,
      primary: unreachable ? 'Try again' : 'Connect',
      onPrimary: !canSubmit || _lookingUp ? null : submit,
      onCancel: widget.close,
      quiet: [useAccount],
      fields: [
        Field(
          label: 'Code',
          note: _canScan
              ? "Scan or paste the code from that Claktory's Settings → "
                    'Devices, or the one factoryd pair prints on a server.'
              : "Paste the code from that Claktory's Settings → Devices, or "
                    'the one factoryd pair prints on a server.',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              TextField(
                controller: _code,
                placeholder: 'Code or link',
                autocorrect: false,
                textCapitalization: TextCapitalization.none,
                autofocus: true,
                onSubmitted: (_) => submit(),
              ),
              if (_canScan) ...[
                const SizedBox(height: Space.s),
                Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: Button(
                    label: 'Scan code',
                    onPressed: () => unawaited(_scan()),
                  ),
                ),
              ],
            ],
          ),
        ),
      ],
    );
  }
}

/// Add a Claktory's frame, as [FormFrame] lays a form out (Cmd+Enter
/// presses [primary]), for its states: none until a row is chosen (the
/// row is the button), no Cancel while a row asks, and [quiet] links at
/// the left of the buttons, wrapping under them where they don't fit.
class AddClaktoryFrame extends StatelessWidget {
  const AddClaktoryFrame({
    super.key,
    required this.title,
    required this.body,
    required this.fields,
    required this.quiet,
    required this.onCancel,
    required this.primary,
    required this.onPrimary,
    this.error,
    this.cancelLabel = 'Cancel',
    this.subtitle,
    this.bodyStrong,
    this.primaryButton,
  });

  final String title;

  /// A line right under [title], in the caption's muted type: Join's
  /// domain.
  final String? subtitle;
  final String? body;

  /// A part of [body] drawn bold: Join's domain.
  final String? bodyStrong;
  final List<Widget> fields;
  final List<Widget> quiet;
  final String? error;

  /// Cancel's words and what it does; no Cancel without it.
  final String cancelLabel;
  final VoidCallback? onCancel;

  /// The primary's words, if there is one, and what it does (null: off).
  final String? primary;
  final VoidCallback? onPrimary;

  /// Drawn in place of [primary]'s button, where it has its own look
  /// (Sign in with Google); [onPrimary] stays Cmd+Enter's.
  final Widget? primaryButton;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final subtitle = this.subtitle;
    final body = this.body;
    final error = this.error;
    final onCancel = this.onCancel;
    final primary = this.primary;
    void submit() {
      if (primary != null) onPrimary?.call();
    }

    final large = largeText(context);
    final action =
        primaryButton ??
        (primary == null
            ? null
            : Button(label: primary, primary: true, onPressed: onPrimary));
    List<Widget> head() => [
      Semantics(
        header: true,
        child: Text(title, style: type.emphasis.copyWith(color: palette.text)),
      ),
      if (subtitle != null) ...[
        const SizedBox(height: Space.xs),
        Text(subtitle, style: type.caption.copyWith(color: palette.textMuted)),
      ],
      if (body != null) ...[
        const SizedBox(height: Space.s),
        Text.rich(
          _strong(
            body,
            bodyStrong,
            type.body.copyWith(color: palette.textMuted),
            palette.text,
          ),
        ),
      ],
      const SizedBox(height: Space.xl),
    ];

    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.enter, meta: true): submit,
        const SingleActivator(LogicalKeyboardKey.enter, control: true): submit,
      },
      child: FocusTraversalGroup(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (!large) ...head(),
            // At the largest text (an iPad's dialog), its words scroll with
            // its fields.
            Flexible(
              child: SingleChildScrollView(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [if (large) ...head(), ...fields],
                ),
              ),
            ),
            if (error != null)
              Padding(
                padding: const EdgeInsets.only(bottom: Space.m),
                child: Text(
                  error,
                  style: type.caption.copyWith(color: palette.danger),
                ),
              ),
            const SizedBox(height: Space.s),
            if (large) ...[
              // Its links on a line of their own, then its buttons beside
              // each other where they fit, else the action over Cancel.
              if (quiet.isNotEmpty) ...[
                Wrap(spacing: Space.m, runSpacing: Space.xs, children: quiet),
                const SizedBox(height: Space.s),
              ],
              OverflowBar(
                alignment: MainAxisAlignment.end,
                spacing: Space.s,
                overflowSpacing: Space.s,
                overflowAlignment: OverflowBarAlignment.end,
                overflowDirection: VerticalDirection.up,
                children: [
                  if (onCancel != null)
                    Button(label: cancelLabel, onPressed: onCancel),
                  ?action,
                ],
              ),
            ] else
              Row(
                children: [
                  Expanded(
                    child: Wrap(
                      spacing: Space.m,
                      runSpacing: Space.xs,
                      children: quiet,
                    ),
                  ),
                  if (onCancel != null) ...[
                    const SizedBox(width: Space.s),
                    Button(label: cancelLabel, onPressed: onCancel),
                  ],
                  if (action != null) ...[
                    const SizedBox(width: Space.s),
                    action,
                  ],
                ],
              ),
          ],
        ),
      ),
    );
  }
}

/// A quiet link: muted words, underlined, a finger's height on touch
/// (Add a Claktory's "Use a code instead").
class QuietLink extends StatelessWidget {
  const QuietLink({super.key, required this.label, required this.onTap});

  final String label;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final touch = touchFirst(context);
    return Semantics(
      button: true,
      label: label,
      container: true,
      onTap: onTap,
      excludeSemantics: true,
      child: Pressable(
        onTap: onTap,
        builder: (context, hovered) => ConstrainedBox(
          constraints: BoxConstraints(
            minHeight: touch ? Metrics.of(context).target : 28,
          ),
          child: Align(
            alignment: AlignmentDirectional.centerStart,
            widthFactor: 1,
            child: Text(
              label,
              style: TypeScale.of(context).body.copyWith(
                color: hovered ? palette.text : palette.textMuted,
                decoration: TextDecoration.underline,
                decorationColor: hovered ? palette.text : palette.textFaint,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// What this device is, for what it's told: "iPhone", "Mac", or on
/// Android "phone" or "tablet" (from the display, not the window).
String get thisDeviceKind => switch (defaultTargetPlatform) {
  TargetPlatform.iOS =>
    deviceCapabilities.idiom == Idiom.pad ? 'iPad' : 'iPhone',
  TargetPlatform.android => AndroidDeviceIdentity.forDisplayShortestSide(
    androidDisplayShortestSide(),
  ).noun,
  TargetPlatform.windows => 'PC',
  _ => 'Mac',
};

/// Whether this device is connected to [machine], connecting, or why it
/// can't connect.
class TunnelLine extends StatelessWidget {
  const TunnelLine({super.key, required this.status, required this.machine});

  final TunnelStatus status;
  final String machine;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final connected = status.phase == TunnelPhase.connected;
    final failed = status.failure != TunnelFailure.none && !connected;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          failed
              ? "Can't connect to $machine"
              : connected
              ? 'Connected to $machine'
              : 'Connecting to $machine…',
          style: TypeScale.of(context).body
              .copyWith(color: failed ? palette.danger : palette.textMuted),
        ),
        Text(
          failed
              ? tunnelAdvice(status, machine, device: thisDeviceKind)
              : 'Private and encrypted.',
          style: TypeScale.of(context).caption
              .copyWith(color: failed ? palette.textMuted : palette.textFaint),
        ),
      ],
    );
  }
}

/// [text] with its first [strong] bold, in [strongColor].
TextSpan _strong(
  String text,
  String? strong,
  TextStyle style,
  Color strongColor,
) {
  final at = strong == null || strong.isEmpty ? -1 : text.indexOf(strong);
  if (at < 0) return TextSpan(text: text, style: style);
  return TextSpan(
    style: style,
    children: [
      TextSpan(text: text.substring(0, at)),
      TextSpan(
        text: strong,
        style: style.copyWith(color: strongColor, fontWeight: FontWeight.w600),
      ),
      TextSpan(text: text.substring(at + strong!.length)),
    ],
  );
}
