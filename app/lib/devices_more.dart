// Settings → Devices' last two rows: this Claktory's key, to say which
// Claktory is meant (adding it to an organization), and where devices look
// it up (RemoteAccess.lookup), changed in a dialog of its own.
import 'dart:async';

import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'controls.dart';
import 'copy_button.dart' show copiedFor, copyCode;
import 'forms.dart';
import 'identity.dart';
import 'mobile/input.dart' show InputKind;
import 'mobile/metrics.dart' show TypeScale;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'settings_view.dart' show SettingRow;

/// The row's and the dialog's title.
const lookupTitle = 'How devices find this Claktory';

/// Where devices look a Claktory up, as the row says it: "Public
/// directory", "Not published", or "Your server: lookup.example.com".
String lookupSummary(Lookup lookup) => switch (lookup.whichKind()) {
  Lookup_Kind.none => 'Not published',
  Lookup_Kind.url => 'Your server: ${_host(lookup.url.url)}',
  _ => 'Public directory',
};

String _host(String url) {
  final host = Uri.tryParse(url.trim())?.host ?? '';
  return host.isEmpty ? url.trim() : host;
}

/// What can be chosen, in the dialog's order.
enum LookupChoice {
  directory(
    'Public directory',
    'Devices look this Claktory up in a free public directory run by n0. '
        "It lists only this Claktory's network addresses, nothing on it.",
  ),
  none(
    "Don't publish",
    'Claktory publishes nothing. Devices reach it only at the addresses '
        'they already know, and may lose it if those change.',
  ),
  server(
    'Your own server',
    'Devices look this Claktory up on a directory server you run.',
  );

  const LookupChoice(this.label, this.caption);

  final String label;
  final String caption;

  static LookupChoice of(Lookup lookup) => switch (lookup.whichKind()) {
    Lookup_Kind.none => none,
    Lookup_Kind.url => server,
    _ => directory,
  };
}

/// The last row: what's chosen, and Change….
class LookupRow extends StatelessWidget {
  const LookupRow({super.key, required this.workspace});

  final Workspace workspace;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return SettingRow(
      label: lookupTitle,
      child: Wrap(
        spacing: Space.m,
        runSpacing: Space.xs,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          Text(
            lookupSummary(workspace.remote.lookup),
            style: TypeScale.of(context).body
                .copyWith(color: palette.textMuted),
          ),
          Button(
            label: 'Change…',
            semanticLabel: 'Change how devices find this Claktory',
            onPressed: () => showModal(
              context,
              (context, close) =>
                  LookupForm(lookup: workspace.remote.lookup, close: close),
            ),
          ),
        ],
      ),
    );
  }
}

/// Changing where devices look this Claktory up: the three choices, each
/// saying what it means; a server's address and whether to identify this
/// Claktory to it. Save sends it; Claktory's refusal shows in its words.
class LookupForm extends StatefulWidget {
  const LookupForm({super.key, required this.lookup, required this.close});

  /// What's set now.
  final Lookup lookup;
  final VoidCallback close;

  @override
  State<LookupForm> createState() => _LookupFormState();
}

class _LookupFormState extends State<LookupForm> {
  late var _choice = LookupChoice.of(widget.lookup);
  late final _url = TextEditingController(
    text: widget.lookup.hasUrl() ? widget.lookup.url.url : '',
  );
  late var _sign = widget.lookup.hasUrl() ? widget.lookup.url.sign : true;
  var _busy = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    _url.addListener(_typed);
  }

  @override
  void dispose() {
    _url.dispose();
    super.dispose();
  }

  void _typed() => setState(() => _error = null);

  Lookup get _chosen => switch (_choice) {
    LookupChoice.directory => Lookup(n0: true),
    LookupChoice.none => Lookup(none: true),
    LookupChoice.server => Lookup(
      url: LookupUrl(url: _url.text.trim(), sign: _sign),
    ),
  };

  /// What's chosen differs from what's set.
  bool get _changed {
    final now = widget.lookup;
    return switch (_choice) {
      LookupChoice.server =>
        !now.hasUrl() ||
            now.url.url != _url.text.trim() ||
            now.url.sign != _sign,
      _ => LookupChoice.of(now) != _choice,
    };
  }

  /// A server's address reads as one; whether Claktory takes it is its
  /// own to say.
  bool get _addressReads {
    final uri = Uri.tryParse(_url.text.trim());
    return uri != null && uri.hasScheme && uri.host.isNotEmpty;
  }

  Future<void> _save() async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await AppScope.of(context).setLookup(_chosen);
      if (mounted) widget.close();
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final ready = _changed && (_choice != LookupChoice.server || _addressReads);
    return FormFrame(
      title: lookupTitle,
      error: _error,
      dirty: _changed,
      submitLabel: _busy ? 'Saving…' : 'Save',
      onSubmit: _busy || !ready ? null : _save,
      onCancel: widget.close,
      fields: [
        for (final choice in LookupChoice.values)
          _ChoiceOption(
            choice: choice,
            chosen: choice == _choice,
            onTap: _busy
                ? null
                : () => setState(() {
                    _choice = choice;
                    _error = null;
                  }),
          ),
        if (_choice == LookupChoice.server) ...[
          Field(
            label: 'Server address',
            child: TextField(
              controller: _url,
              autofocus: _url.text.isEmpty,
              placeholder: 'https://lookup.example.com',
              kind: InputKind.url,
              onSubmitted: (_) {
                if (!_busy && ready) unawaited(_save());
              },
            ),
          ),
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Toggle(
                value: _sign,
                label: 'Identify this Claktory to the server',
                onChanged: _busy ? null : (on) => setState(() => _sign = on),
              ),
              const SizedBox(width: Space.s),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      'Identify this Claktory to the server',
                      style: type.body.copyWith(color: palette.text),
                    ),
                    Text(
                      'For a server that answers only Claktories it knows.',
                      style: type.caption.copyWith(color: palette.textMuted),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ],
      ],
    );
  }
}

/// One of the three: a row with a hairline, a ring filled in signal while
/// it's the one chosen, its name and what it means.
class _ChoiceOption extends StatelessWidget {
  const _ChoiceOption({
    required this.choice,
    required this.chosen,
    required this.onTap,
  });

  final LookupChoice choice;
  final bool chosen;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Semantics(
      inMutuallyExclusiveGroup: true,
      checked: chosen,
      button: true,
      label: choice.label,
      hint: choice.caption,
      onTap: onTap,
      excludeSemantics: true,
      child: Pressable(
        onTap: onTap,
        builder: (context, hovered) => Container(
          padding: const EdgeInsets.all(Space.m),
          decoration: BoxDecoration(
            color: chosen
                ? palette.selected
                : hovered
                ? palette.hover
                : null,
            border: Border.all(
              color: chosen ? palette.textMuted : palette.hairline,
            ),
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 2),
                child: _Ring(on: chosen),
              ),
              const SizedBox(width: Space.s),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      choice.label,
                      style: type.label.copyWith(color: palette.text),
                    ),
                    const SizedBox(height: 2),
                    Text(
                      choice.caption,
                      style: type.caption.copyWith(color: palette.textMuted),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _Ring extends StatelessWidget {
  const _Ring({required this.on});

  final bool on;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Container(
      width: 16,
      height: 16,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        shape: BoxShape.circle,
        border: Border.all(
          color: on ? palette.signal : palette.textFaint,
          width: 1.5,
        ),
      ),
      child: on
          ? Container(
              width: 8,
              height: 8,
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                color: palette.signal,
              ),
            )
          : null,
    );
  }
}

/// This Claktory's key (RemoteAccess.endpoint_id), whole, in mono, with
/// Copy; a long press on it copies it on touch. Nothing while there's none.
class ClaktoryKeyRow extends StatefulWidget {
  const ClaktoryKeyRow({super.key, required this.workspace});

  final Workspace workspace;

  @override
  State<ClaktoryKeyRow> createState() => _ClaktoryKeyRowState();
}

class _ClaktoryKeyRowState extends State<ClaktoryKeyRow> {
  var _copied = false;
  Timer? _done;

  @override
  void dispose() {
    _done?.cancel();
    super.dispose();
  }

  Future<void> _copy() async {
    await copyCode(context, widget.workspace.remote.endpointId);
    if (!mounted) return;
    setState(() => _copied = true);
    _done?.cancel();
    _done = Timer(copiedFor, () {
      if (mounted) setState(() => _copied = false);
    });
  }

  @override
  Widget build(BuildContext context) {
    final key = widget.workspace.remote.endpointId;
    if (key.isEmpty) return const SizedBox.shrink();
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return SettingRow(
      label: "This Claktory's key",
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(
                child: GestureDetector(
                  onLongPress: touchFirst(context) ? _copy : null,
                  child: Text(
                    key,
                    style: type.body.copyWith(
                      color: palette.text,
                      fontFamily: TextStyles.mono,
                    ),
                  ),
                ),
              ),
              const SizedBox(width: Space.s),
              Button(
                label: _copied ? 'Copied' : 'Copy',
                semanticLabel: "Copy this Claktory's key",
                onPressed: _copy,
              ),
            ],
          ),
          const SizedBox(height: Space.xs),
          Text(
            'Safe to share. Give it to someone who needs to know which '
            'Claktory you mean, such as to add it to an organization.',
            style: type.caption.copyWith(color: palette.textMuted),
          ),
        ],
      ),
    );
  }
}
