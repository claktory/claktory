import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'controls.dart';
import 'forms.dart' show FormFrame;
import 'extensions.dart' show logTime;
import 'find.dart' show RenderedFindScope;
import 'identity.dart';
import 'mobile/input.dart' show InputKind;
import 'mobile/lines.dart';
import 'mobile/presentation.dart';
import 'mobile/metrics.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'state.dart';
import 'tell_rivet.dart';

/// An agent's monitors: what will prompt it later. Active ones first, then
/// the paused and failed ones (which can be resumed), then those that ended
/// in the last week. Each says what it waits for, when it next fires
/// (ticking), when it last did and how often; a click shows the prompt it
/// sends. Underneath, quietly, what else will wake the agent.
class MonitorsView extends StatelessWidget {
  const MonitorsView({
    super.key,
    required this.monitors,
    required this.agentId,
  });

  final Monitors monitors;

  /// Whose monitors they are.
  final String agentId;

  /// Searchable with ⌘F, by the words it shows (find.dart).
  @override
  Widget build(BuildContext context) =>
      RenderedFindScope(placeholder: 'Search monitors', child: _view(context));

  Widget _view(BuildContext context) {
    final store = AppScope.of(context).workspace;
    List<Monitor> inState(Set<MonitorState> states) => [
      for (final monitor in monitors.monitors)
        if (states.contains(monitor.state)) monitor,
    ];
    final active = inState({MonitorState.MONITOR_STATE_ACTIVE});
    final paused = inState({
      MonitorState.MONITOR_STATE_PAUSED,
      MonitorState.MONITOR_STATE_ERROR,
    });
    final ended = inState({
      MonitorState.MONITOR_STATE_DONE,
      MonitorState.MONITOR_STATE_CANCELLED,
    });
    Widget item(Monitor monitor) => MonitorRow(
      key: ValueKey(monitor.id),
      monitor: monitor,
      agentId: agentId,
      store: store,
    );
    return ListenableBuilder(
      listenable: store,
      builder: (context, _) => ListView(
        // All of it laid out, for find.
        scrollCacheExtent: RenderedFindScope.everything,
        padding: const EdgeInsets.fromLTRB(Space.s, Space.s, Space.s, Space.l),
        children: [
          // Each selectable where the pointer is at any zoom.
          for (final child in <Widget>[
            if (monitors.monitors.isEmpty)
              const _Line(
                'No monitors yet. The agent adds one when it needs to '
                'come back to something later.',
              ),
            if (active.isNotEmpty) ...[
              const _Heading('Active'),
              for (final monitor in active) item(monitor),
            ],
            if (paused.isNotEmpty) ...[
              const _Heading('Paused'),
              for (final monitor in paused) item(monitor),
            ],
            if (ended.isNotEmpty) ...[
              const _Heading('Ended'),
              for (final monitor in ended) item(monitor),
            ],
            if (monitors.builtins.isNotEmpty) ...[
              const _Heading('Also wakes it'),
              for (final line in monitors.builtins) _Line(line, caption: true),
            ],
          ])
            ScrolledSelection(
              key: child.key == null ? null : ValueKey(child.key),
              child: child,
            ),
        ],
      ),
    );
  }
}

class _Heading extends StatelessWidget {
  const _Heading(this.text);

  final String text;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Padding(
      padding: const EdgeInsets.fromLTRB(Space.s, Space.m, Space.s, Space.xs),
      child: Text(
        text,
        style: TypeScale.of(context).caption
            .copyWith(color: palette.textFaint, fontWeight: FontWeight.w500),
      ),
    );
  }
}

/// A quiet line: the empty list, or one of the other things that wake it.
class _Line extends StatelessWidget {
  const _Line(this.text, {this.caption = false});

  final String text;
  final bool caption;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(
        horizontal: Space.s,
        vertical: Space.xs,
      ),
      child: Text(
        text,
        style: caption
            ? TypeScale.of(context).caption.copyWith(color: palette.textMuted)
            : TypeScale.of(context).body.copyWith(color: palette.textFaint),
      ),
    );
  }
}

/// What a monitor's state is called, with why when there's a reason:
/// "Paused by the person", "Failed: its command kept failing".
String monitorStateLabel(Monitor monitor) {
  final reason = monitor.reason;
  return switch (monitor.state) {
    MonitorState.MONITOR_STATE_ACTIVE => 'Active',
    MonitorState.MONITOR_STATE_PAUSED =>
      reason.isEmpty ? 'Paused' : 'Paused $reason',
    MonitorState.MONITOR_STATE_DONE =>
      reason.isEmpty ? 'Done' : 'Done: $reason',
    MonitorState.MONITOR_STATE_CANCELLED =>
      reason.isEmpty ? 'Cancelled' : 'Cancelled $reason',
    MonitorState.MONITOR_STATE_ERROR =>
      reason.isEmpty ? 'Failed' : 'Failed: $reason',
    _ => '',
  };
}

/// Why an active monitor doesn't run now (AgentMonitor.held).
String monitorHeldLabel(MonitorHeld held) => switch (held) {
  MonitorHeld.MONITOR_HELD_EXTENSION_OFF =>
    'Not running: Monitors is turned off for this agent',
  MonitorHeld.MONITOR_HELD_PROJECT_ARCHIVED =>
    'Not running: its project is archived',
  _ => '',
};

/// When an active monitor next fires: "next in 4m 12s", "due now"; empty
/// when it has no time.
String nextDueLabel(Monitor monitor, DateTime now) {
  if (monitor.state != MonitorState.MONITOR_STATE_ACTIVE ||
      monitor.nextDue <= 0) {
    return '';
  }
  final left = monitor.nextDue.toInt() - now.millisecondsSinceEpoch;
  if (left <= 0) return 'due now';
  // Rounded up, so it says 0s only as it comes due.
  final seconds = (left / 1000).ceil();
  return 'next in ${formatDuration(Duration(seconds: seconds), whole: true)}';
}

/// How often [monitor] has fired: "1 fire", "3 fires", "2 of 5 fires".
String firesLabel(Monitor monitor) => monitor.maxFires > 0
    ? '${monitor.fires} of ${monitor.maxFires} fires'
    : monitor.fires == 1
    ? '1 fire'
    : '${monitor.fires} fires';

/// One monitor: its dot and name, what it waits for, and under it its
/// number, state, next and last fire and how many; Pause or Resume and
/// Cancel while it hasn't ended.
class MonitorRow extends StatefulWidget {
  const MonitorRow({
    super.key,
    required this.monitor,
    required this.agentId,
    required this.store,
    this.held = MonitorHeld.MONITOR_HELD_UNSPECIFIED,
    this.more,
    this.opened = false,
  });

  final Monitor monitor;
  final String agentId;
  final WorkspaceStore store;

  /// Why an active monitor doesn't run now (AgentMonitor.held), as the
  /// Monitors page knows: it says "Not running" and why.
  final MonitorHeld held;

  /// More under the prompt once it's open: the Monitors page's history.
  final WidgetBuilder? more;

  /// Something opened its place at this monitor: it opens, as a click on
  /// it would.
  final bool opened;

  @override
  State<MonitorRow> createState() => _MonitorRowState();
}

class _MonitorRowState extends State<MonitorRow> {
  late var _open = widget.opened;
  var _busy = false;

  /// The monitor as it is now, for its prompt's editor while it's open.
  late final _now = ValueNotifier(widget.monitor);

  /// Why the last change was refused, until the monitor changes.
  String? _error;

  @override
  void didUpdateWidget(MonitorRow old) {
    super.didUpdateWidget(old);
    if (widget.opened && !old.opened) _open = true;
    if (old.monitor != widget.monitor) {
      _error = null;
      _busy = false;
      _now.value = widget.monitor;
    }
  }

  @override
  void dispose() {
    _now.dispose();
    super.dispose();
  }

  /// Changes what it tells the agent, in a form; everything else about it
  /// stays.
  Future<void> _edit() => showModal(
    context,
    (context, close) =>
        _PromptForm(agentId: widget.agentId, monitor: _now, close: close),
  );

  Future<void> _change(MonitorAction action) async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await AppScope.of(context)
          .changeMonitor(widget.agentId, widget.monitor.id, action);
      // The view that follows shows the change; until then, nothing more.
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = failure.message;
        });
      }
    }
  }

  /// On a phone Cancel asks first: it can't be undone, and a finger can
  /// land on it by mistake.
  Future<void> _cancel() async {
    if (isPhoneLayout(context)) {
      final sure = await showActions<bool>(
        context,
        title: widget.monitor.name,
        message: "It won't fire again.",
        actions: const [SheetAction('Cancel monitor', true, destructive: true)],
        cancelLabel: 'Keep monitor',
      );
      if (sure != true || !mounted) return;
    }
    await _change(MonitorAction.MONITOR_ACTION_CANCEL);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final phone = isPhoneLayout(context);
    final monitor = widget.monitor;
    final state = monitor.state;
    final active = state == MonitorState.MONITOR_STATE_ACTIVE;
    final held = active && widget.held != MonitorHeld.MONITOR_HELD_UNSPECIFIED;
    final failed = state == MonitorState.MONITOR_STATE_ERROR;
    final ended =
        state == MonitorState.MONITOR_STATE_DONE ||
        state == MonitorState.MONITOR_STATE_CANCELLED;
    final caption = TypeScale.of(context).caption.copyWith(
      color: palette.textFaint,
      fontFeatures: const [FontFeature.tabularFigures()],
    );
    final muted = caption.copyWith(color: palette.textMuted);
    final setter = monitor.createdBy.isEmpty
        ? null
        : widget.store.agent(monitor.createdBy);
    final fires = firesLabel(monitor);
    DateTime time(int ms) => DateTime.fromMillisecondsSinceEpoch(ms);
    final actions = ended
        ? const <Widget>[]
        : [
            Button(
              label: active ? 'Pause' : 'Resume',
              onPressed: _busy
                  ? null
                  : () => _change(
                      active
                          ? MonitorAction.MONITOR_ACTION_PAUSE
                          : MonitorAction.MONITOR_ACTION_RESUME,
                    ),
            ),
            Button(label: 'Cancel', onPressed: _busy ? null : _cancel),
          ];
    final edit = ended
        ? null
        : Button(label: 'Edit…', onPressed: _busy ? null : _edit);
    return Semantics(
      container: true,
      expanded: _open,
      child: Pressable(
        onTap: () => setState(() => _open = !_open),
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(minHeight: phone ? Touch.target : 0),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.s,
            vertical: Space.s - 2,
          ),
          decoration: BoxDecoration(
            color: hovered ? palette.hover : null,
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(
                width: Space.l + 2,
                height: 18,
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: Dot(
                    color: held
                        ? palette.textMuted
                        : active
                        ? palette.signal
                        : failed
                        ? palette.danger
                        : ended
                        ? palette.textFaint
                        : palette.textMuted,
                  ),
                ),
              ),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      monitor.name,
                      maxLines: _open ? null : 1,
                      overflow: _open ? null : TextOverflow.ellipsis,
                      style: TypeScale.of(context).label.copyWith(
                        color: ended ? palette.textMuted : palette.text,
                      ),
                    ),
                    Text(
                      monitor.when,
                      maxLines: _open ? null : 2,
                      overflow: _open ? null : TextOverflow.ellipsis,
                      style: TypeScale.of(context).body
                          .copyWith(color: palette.textMuted),
                    ),
                    const SizedBox(height: 2),
                    // What's known about it, wrapping in a narrow panel.
                    Wrap(
                      spacing: Space.s,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        Text('m${monitor.id}', style: caption),
                        if (held)
                          Text(monitorHeldLabel(widget.held), style: muted),
                        if (!active)
                          Text(
                            monitorStateLabel(monitor),
                            style: muted.copyWith(
                              color: failed ? palette.danger : null,
                            ),
                          ),
                        if (failed)
                          TellRivet(
                            error: monitorStateLabel(monitor),
                            about:
                                'Monitor m${monitor.id} ("${monitor.name}") of '
                                'agent ${widget.agentId} failed.',
                            link: true,
                          ),
                        if (active && !held && monitor.nextDue > 0)
                          Ticking(
                            active: true,
                            builder: (context, now) =>
                                Text(nextDueLabel(monitor, now), style: muted),
                          ),
                        Text(
                          monitor.lastFired > 0
                              ? 'last fired ${logTime(time(monitor.lastFired.toInt()))}'
                              : 'never fired',
                          style: caption,
                        ),
                        Text(fires, style: caption),
                        if (monitor.until > 0 && !ended)
                          Text(
                            'until ${logTime(time(monitor.until.toInt()))}',
                            style: caption,
                          ),
                        if (monitor.idleOnly)
                          Text('while idle', style: caption),
                      ],
                    ),
                    if (_error != null)
                      Padding(
                        padding: const EdgeInsets.only(top: 2),
                        child: ErrorLine(
                          _error!,
                          about:
                              'Changing monitor m${monitor.id} of agent '
                              '${widget.agentId} was refused.',
                        ),
                      ),
                    if (_open) ...[
                      const SizedBox(height: Space.s),
                      Text(
                        'Tells it · ${firesLabel(monitor)}',
                        style: TypeScale.of(context).caption
                            .copyWith(color: palette.textFaint),
                      ),
                      const SizedBox(height: 2),
                      Text(
                        monitor.prompt,
                        style: TypeScale.of(context).body
                            .copyWith(color: palette.text),
                      ),
                      const SizedBox(height: Space.xs),
                      Text.rich(
                        TextSpan(
                          children: [
                            TextSpan(
                              text:
                                  'Set ${logTime(time(monitor.created.toInt()))} by ',
                            ),
                            TextSpan(
                              text: monitor.createdBy.isEmpty
                                  ? 'you'
                                  : setter?.name ?? monitor.createdBy,
                              style: TextStyle(
                                color: setter == null
                                    ? palette.textMuted
                                    : agentColor(setter.color),
                              ),
                            ),
                          ],
                        ),
                        style: caption,
                      ),
                      if (!phone && edit != null) ...[
                        const SizedBox(height: Space.s),
                        Align(alignment: Alignment.centerLeft, child: edit),
                      ],
                    ],
                    if (_open && widget.more != null) widget.more!(context),
                    // On a phone its actions are under it once it's open:
                    // beside it they'd leave its name no room.
                    if (phone && _open && actions.isNotEmpty) ...[
                      const SizedBox(height: Space.s),
                      ControlsLine(children: [?edit, ...actions]),
                    ],
                  ],
                ),
              ),
              if (!phone && !ended) ...[
                const SizedBox(width: Space.s),
                ...actions,
              ],
              const SizedBox(width: Space.xs),
              SizedBox(
                height: ended || phone ? 18 : 28,
                child: Center(
                  child: Chevron(
                    color: hovered ? palette.textMuted : palette.textFaint,
                    down: _open,
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Changing what a monitor tells its agent when it fires: its prompt,
/// nothing else. Its name, schedule, fires and history stay; how often it
/// has fired shows as it goes on firing.
class _PromptForm extends StatefulWidget {
  const _PromptForm({
    required this.agentId,
    required this.monitor,
    required this.close,
  });

  final String agentId;
  final ValueListenable<Monitor> monitor;
  final VoidCallback close;

  @override
  State<_PromptForm> createState() => _PromptFormState();
}

class _PromptFormState extends State<_PromptForm> {
  late final _text = TextEditingController(text: widget.monitor.value.prompt);
  var _saving = false;
  String? _error;

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    final prompt = _text.text.trim();
    final monitor = widget.monitor.value;
    if (_saving || prompt.isEmpty) return;
    if (prompt == monitor.prompt) {
      widget.close();
      return;
    }
    setState(() {
      _saving = true;
      _error = null;
    });
    try {
      await AppScope.of(context)
          .editMonitor(widget.agentId, monitor.id, prompt);
      widget.close();
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _saving = false;
          _error = failure.message;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([widget.monitor, _text]),
    builder: (context, _) => _form(widget.monitor.value),
  );

  Widget _form(Monitor monitor) => FormFrame(
    title: 'Edit ${monitor.name}',
    error: _error,
    submitLabel: 'Save',
    onSubmit: _saving || _text.text.trim().isEmpty ? null : _save,
    onCancel: widget.close,
    fields: [
      Field(
        label: 'Tells it',
        note:
            'What the agent is told each time it fires. It keeps its '
            'schedule and history; ${firesLabel(monitor)} so far.',
        child: TextField(
          controller: _text,
          autofocus: true,
          minLines: 3,
          maxLines: 12,
          semanticsLabel: 'Tells it',
          kind: InputKind.multiline,
        ),
      ),
    ],
  );
}
