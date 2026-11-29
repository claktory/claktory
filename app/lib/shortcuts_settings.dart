import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'controls.dart';
import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'settings_shell.dart' show SettingAnchor;
import 'settings_view.dart' show SettingRequests, SettingRow;
import 'shortcuts.dart';

/// Settings' Shortcuts: each action with its keys and mouse buttons. Each
/// of Claktory's own can be turned off and on again, a key of the person's
/// recorded and removed, and Restore defaults puts them back. They're the
/// Claktory's (config.json's "shortcuts"), the same on every device.
class ShortcutSettings extends StatelessWidget {
  const ShortcutSettings({super.key, required this.workspace});

  final Workspace workspace;

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      for (final action in ShortcutAction.values)
        SettingAnchor(
          id: 'shortcut-${action.id}',
          child: _ActionShortcuts(
            action: action,
            state: shortcutIn(workspace, action),
          ),
        ),
    ],
  );
}

class _ActionShortcuts extends StatefulWidget {
  const _ActionShortcuts({required this.action, required this.state});

  final ShortcutAction action;
  final ShortcutState state;

  @override
  State<_ActionShortcuts> createState() => _ActionShortcutsState();
}

class _ActionShortcutsState extends State<_ActionShortcuts>
    with SettingRequests {
  var _recording = false;

  /// The backend's refusal of the keys last recorded, in this device's
  /// words: a key to choose differently, not a failure to report.
  String? _refused;

  ShortcutState get _state => widget.state;

  /// What it shows: Claktory's own first, on or off, then the person's.
  List<({KeyBinding binding, bool isDefault, bool on})> get _rows => [
    for (final binding in _state.defaults)
      (
        binding: binding,
        isDefault: true,
        on: _state.bindings.any((b) => sameBinding(b, binding)),
      ),
    for (final binding in _state.bindings)
      if (!_state.defaults.any((d) => sameBinding(d, binding)))
        (binding: binding, isDefault: false, on: true),
  ];

  /// [bindings] in effect from now on, in the order they show.
  Future<void> _set(List<KeyBinding> bindings) {
    if (_refused != null) setState(() => _refused = null);
    return run(
      () => AppScope.of(context).setShortcut(
        widget.action.id,
        bindings: [for (final binding in bindings) toProto(binding)],
      ),
    );
  }

  void _turn(KeyBinding binding, bool on) => _set([
    for (final row in _rows)
      if (sameBinding(row.binding, binding) ? on : row.on) row.binding,
  ]);

  void _remove(KeyBinding binding) => _set([
    for (final b in _state.bindings)
      if (!sameBinding(b, binding)) b,
  ]);

  Future<void> _recorded(String keys) async {
    setState(() {
      _recording = false;
      _refused = null;
    });
    await _set([..._state.bindings, (keys: keys, platforms: const [])]);
    final refusal = failure;
    if (!mounted || refusal == null) return;
    setState(() {
      failure = null;
      _refused = inKeysHere(refusal, [
        keys,
        for (final actions in defaultBindings.values)
          for (final binding in actions) binding.keys,
        for (final binding in _state.bindings) binding.keys,
      ]);
    });
  }

  void _record(bool on) => setState(() {
    _recording = on;
    _refused = null;
    failure = null;
  });

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final label = widget.action.label;
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.m),
      child: SettingRow(
        label: label,
        top: true,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            for (final row in _rows)
              Padding(
                padding: const EdgeInsets.only(bottom: Space.s),
                child: Row(
                  children: [
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            keysLabel(row.binding.keys),
                            style: type.body.copyWith(
                              color: row.on ? palette.text : palette.textMuted,
                            ),
                          ),
                          if (platformsLabel(row.binding) case final only
                              when only.isNotEmpty)
                            Text(
                              'On $only only',
                              style: type.caption.copyWith(
                                color: palette.textMuted,
                              ),
                            ),
                        ],
                      ),
                    ),
                    const SizedBox(width: Space.m),
                    if (row.isDefault)
                      Toggle(
                        value: row.on,
                        label: '$label: ${keysLabel(row.binding.keys)}',
                        onChanged: (on) => _turn(row.binding, on),
                      )
                    else
                      Button(
                        label: 'Remove',
                        onPressed: () => _remove(row.binding),
                      ),
                  ],
                ),
              ),
            if (_recording)
              _Recorder(
                action: label,
                onKeys: _recorded,
                onCancel: () => _record(false),
              )
            else
              Wrap(
                spacing: Space.s,
                runSpacing: Space.s,
                children: [
                  Button(label: 'Record key…', onPressed: () => _record(true)),
                  if (_state.changed)
                    Button(
                      label: 'Restore defaults',
                      onPressed: () => run(
                        () =>
                            AppScope.of(context)
                                .setShortcut(widget.action.id, reset: true),
                      ),
                    ),
                ],
              ),
            if (_refused case final refused?)
              Padding(
                padding: const EdgeInsets.only(top: Space.s),
                child: Text(
                  refused,
                  style: type.caption.copyWith(color: palette.danger),
                ),
              ),
            failureLine(palette),
          ],
        ),
      ),
    );
  }
}

/// Waits for the keys to record: modifiers and one key. Esc on its own
/// cancels. It takes the keys as it shows, even from what held them around
/// it (an expanded pane), which autofocus alone wouldn't.
class _Recorder extends StatefulWidget {
  const _Recorder({
    required this.action,
    required this.onKeys,
    required this.onCancel,
  });

  final String action;
  final ValueChanged<String> onKeys;
  final VoidCallback onCancel;

  @override
  State<_Recorder> createState() => _RecorderState();
}

class _RecorderState extends State<_Recorder> {
  final _keys = FocusNode(debugLabel: 'Shortcut recorder');

  /// What had the keys before, which gets them back once it's done.
  FocusNode? _before;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      _before = FocusManager.instance.primaryFocus;
      _keys.requestFocus();
    });
  }

  @override
  void dispose() {
    final before = _before;
    if (_keys.hasFocus && before != null && before.context != null) {
      before.requestFocus();
    }
    _keys.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final action = widget.action;
    return Focus(
      focusNode: _keys,
      onKeyEvent: (node, event) {
        if (event is! KeyDownEvent) return KeyEventResult.handled;
        final keys = keysOf(event, HardwareKeyboard.instance);
        if (keys == null) return KeyEventResult.handled;
        if (keys == 'Escape') {
          widget.onCancel();
        } else {
          widget.onKeys(keys);
        }
        return KeyEventResult.handled;
      },
      child: Row(
        children: [
          Expanded(
            child: Text(
              'Press the keys for $action. Esc cancels.',
              style: TypeScale.of(context).body.copyWith(color: palette.signal),
            ),
          ),
          const SizedBox(width: Space.m),
          Button(label: 'Cancel', onPressed: widget.onCancel),
        ],
      ),
    );
  }
}
