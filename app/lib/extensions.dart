import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'checklist.dart';
import 'backend.dart';
import 'controls.dart';
import 'database.dart';
import 'extension_about.dart';
import 'identity.dart';
import 'mobile/header.dart';
import 'mobile/metrics.dart';
import 'memory.dart';
import 'messaging.dart';
import 'monitors.dart';
import 'resources.dart';
import 'secrets.dart' show AgentSecretsPanel;
import 'tasks.dart';
import 'pipe_reports.dart' show ReportsPanel, containedKeeps;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'selection.dart';
import 'windows_caption.dart' show CaptionGap;

export 'checklist.dart' show StatusMark, statusLabel;

/// Width of an extension's panel on the right by default; the person can
/// drag it between [panelMinWidth] and [panelMaxWidth]
/// (`Settings.panel_width`), as far as the window has room.
const panelWidth = 320.0;
const panelMinWidth = 280.0;
const panelMaxWidth = 800.0;

/// [agent]'s settings for extension [id], or null when it has none.
AgentExtension? agentExtension(Agent agent, String id) {
  for (final extension in agent.extensions) {
    if (extension.id == id) return extension;
  }
  return null;
}

/// The extensions turned on for [agent], in the workspace's order; for one
/// limited to a pipe or reading reports, only those it can still use.
List<Extension> enabledExtensions(Workspace workspace, Agent agent) => [
  for (final extension in workspace.extensions)
    if ((agentExtension(agent, extension.id)?.enabled ?? false) &&
        containedKeeps(agent, extension.id))
      extension,
];

/// The extension whose panel shows beside [agent]: the one it has open
/// (each agent remembers its own), if [agent] has that extension on.
Extension? openPanelOf(Workspace workspace, Agent? agent) {
  if (agent == null || agent.openPanel.isEmpty) return null;
  for (final extension in enabledExtensions(workspace, agent)) {
    if (extension.id == agent.openPanel) return extension;
  }
  return null;
}

/// Over the conversation (a window with no room beside it): Esc closes
/// [agent]'s panel. It takes the focus as it opens, so Esc reaches it;
/// a click back in the conversation leaves it open until Close.
class EscClosesPanel extends StatelessWidget {
  const EscClosesPanel({super.key, required this.agent, required this.child});

  final Agent agent;
  final Widget child;

  @override
  Widget build(BuildContext context) => CallbackShortcuts(
    bindings: {
      const SingleActivator(LogicalKeyboardKey.escape): () =>
          fireAndLog(AppScope.of(context).openPanel(agent.id, '')),
    },
    child: FocusScope(autofocus: true, child: child),
  );
}

/// An extension's panel on the right of the window, beside [agent]: its
/// title and a close button, over what the backend sends for it. [bare],
/// only what the backend sends, for a pane whose header names it.
class ExtensionPanel extends StatelessWidget {
  const ExtensionPanel({
    super.key,
    required this.extension,
    required this.agent,
    this.width = panelWidth,
    this.bare = false,
  });

  final Extension extension;
  final Agent agent;

  /// Its sheet's width on a phone.
  final double width;

  final bool bare;

  String _title(ExtensionView? view) =>
      view == null || view.title.isEmpty ? extension.name : view.title;

  void _close(Backend backend) => fireAndLog(backend.openPanel(agent.id, ''));

  /// On a phone, a sheet's content: its name and Close in a row a finger's
  /// height, as a sheet's title is, over the panel.
  Widget _phone(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.extensionView,
      builder: (context, _) {
        final view = backend.extensionView.of(extension.id, agent.id);
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsetsDirectional.only(
                start: Touch.gutter,
                end: Space.xs,
              ),
              child: ConstrainedBox(
                constraints: const BoxConstraints(minHeight: Touch.target),
                child: Row(
                  children: [
                    Expanded(
                      child: Semantics(
                        header: true,
                        child: Text(
                          _title(view),
                          style: PhoneType.emphasis.copyWith(
                            color: palette.text,
                          ),
                        ),
                      ),
                    ),
                    HeaderButton(
                      label: 'Close ${extension.name}',
                      onTap: () => _close(backend),
                      glyph: (color) => CloseGlyph(color: color),
                    ),
                  ],
                ),
              ),
            ),
            Expanded(child: SelectableArea(child: _body(context, view))),
          ],
        );
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    if (bare) {
      final backend = AppScope.of(context);
      return ListenableBuilder(
        listenable: backend.extensionView,
        builder: (context, _) => SelectableArea(
          child: _body(
            context,
            backend.extensionView.of(extension.id, agent.id),
          ),
        ),
      );
    }
    if (isPhoneLayout(context)) return _phone(context);
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    return DecoratedBox(
      decoration: BoxDecoration(
        color: palette.sidebar,
        border: Border(left: BorderSide(color: palette.hairline)),
      ),
      child: SizedBox(
        width: width,
        child: ListenableBuilder(
          listenable: backend.extensionView,
          builder: (context, _) {
            final view = backend.extensionView.of(extension.id, agent.id);
            return Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                WindowDrag(
                  child: Container(
                    // The title bar's height, taller when large text needs
                    // it (an iPad at accessibility sizes), never cut.
                    constraints: const BoxConstraints(
                      minHeight: titleBarHeight,
                    ),
                    padding: const EdgeInsets.fromLTRB(
                      Space.l,
                      Space.xs,
                      Space.s,
                      Space.xs,
                    ),
                    decoration: BoxDecoration(
                      border: Border(
                        bottom: BorderSide(color: palette.hairline),
                      ),
                    ),
                    child: CaptionGap(
                      gap: Space.s,
                      child: Row(
                        children: [
                          Expanded(
                            child: Text(
                              _title(view),
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: TypeScale.of(context).label
                                  .copyWith(color: palette.text),
                            ),
                          ),
                          GlyphButton(
                            label: 'Close ${extension.name}',
                            active: false,
                            onTap: () => _close(backend),
                            glyph: (color) => CloseGlyph(color: color),
                          ),
                        ],
                      ),
                    ),
                  ),
                ),
                Expanded(child: SelectableArea(child: _body(context, view))),
              ],
            );
          },
        ),
      ),
    );
  }

  Widget _body(BuildContext context, ExtensionView? view) {
    final palette = Palette.of(context);
    // Secrets has no view: the vault the workspace carries says what the
    // agent has.
    if (extension.id == 'secrets') return AgentSecretsPanel(agentId: agent.id);
    // Reports: the reports themselves, a reader's or its pipe's.
    if (extension.id == 'handoff') {
      return ReportsPanel(extension: extension, agent: agent);
    }
    // Others with no view of their own say what they do.
    if (!hasExtensionView(extension)) {
      return ExtensionAbout(extension: extension, agentId: agent.id);
    }
    // Until the backend sends the view, there's nothing true to show.
    if (view == null) return const SizedBox.shrink();
    switch (view.whichBody()) {
      case ExtensionView_Body.checklist:
        return ChecklistView(checklist: view.checklist, agentId: view.agentId);
      case ExtensionView_Body.memory:
        return MemoryView(memory: view.memory);
      case ExtensionView_Body.messaging:
        return MessagingView(messaging: view.messaging, agentId: view.agentId);
      case ExtensionView_Body.tasks:
        return TasksView(tasks: view.tasks, agentId: view.agentId);
      case ExtensionView_Body.monitors:
        return MonitorsView(monitors: view.monitors, agentId: view.agentId);
      case ExtensionView_Body.database:
        return DatabaseView(database: view.database);
      case ExtensionView_Body.resources:
        return ResourcesView(resources: view.resources);
      case ExtensionView_Body.notSet:
        return Padding(
          padding: const EdgeInsets.all(Space.l),
          child: Text(
            'This panel needs a newer Claktory.',
            style: TypeScale.of(context).body
                .copyWith(color: palette.textFaint),
          ),
        );
    }
  }
}

/// "at 14:00", or "24 Nov at 14:00" on another day than [now]'s.
String atTime(int ms, DateTime now) {
  final time = DateTime.fromMillisecondsSinceEpoch(ms);
  final clock = logTime(time, now: time);
  final sameDay =
      time.year == now.year && time.month == now.month && time.day == now.day;
  return sameDay
      ? 'at $clock'
      : '${time.day} ${_months[time.month - 1]} at $clock';
}

/// [text] cut at a word to at most [max] characters, with "…" when cut.
String shortened(String text, int max) {
  if (text.length <= max) return text;
  final cut = text.lastIndexOf(' ', max);
  return '${text.substring(0, cut > 0 ? cut : max).trimRight()}…';
}

const _weekdays = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
const _months = [
  'Jan',
  'Feb',
  'Mar',
  'Apr',
  'May',
  'Jun',
  'Jul',
  'Aug',
  'Sep',
  'Oct',
  'Nov',
  'Dec',
];

/// A day heading: "Today", "Yesterday", "Mon 16 Nov", with the year when
/// it isn't this one.
String dayLabel(DateTime day, DateTime now) {
  final today = DateTime(now.year, now.month, now.day);
  final date = DateTime(day.year, day.month, day.day);
  if (date == today) return 'Today';
  if (date == DateTime(today.year, today.month, today.day - 1)) {
    return 'Yesterday';
  }
  final label =
      '${_weekdays[date.weekday - 1]} ${date.day} ${_months[date.month - 1]}';
  return date.year == now.year ? label : '$label ${date.year}';
}

/// When a log update was made: "14:02" today, "16 Nov 14:02" before.
String logTime(DateTime time, {DateTime? now}) {
  now ??= DateTime.now();
  final clock =
      '${time.hour.toString().padLeft(2, '0')}:'
      '${time.minute.toString().padLeft(2, '0')}';
  final sameDay =
      time.year == now.year && time.month == now.month && time.day == now.day;
  return sameDay ? clock : '${time.day} ${_months[time.month - 1]} $clock';
}
