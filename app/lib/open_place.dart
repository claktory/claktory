import 'package:clock/clock.dart';
import 'package:flutter/widgets.dart';

import 'agent_menu.dart' show showAgentSettings;
import 'app_dock.dart' show closeExpandedApp, openAppsTab;
import 'chats.dart' show openChat;
import 'controls.dart' show showModal;
import 'explorer.dart' show openFile;
import 'forms.dart' show ProjectSettingsForm;
import 'pipes.dart' show openPipe;
import 'backend.dart';
import 'checklist_reply.dart' show showChecklistItem;
import 'ipad/workbench.dart' show WorkbenchScope;
import 'layout.dart' show chatKind, layoutOf, leaves;
import 'mobile/navigation.dart' show PhoneRoutes;
import 'monitors_overview.dart' show monitorKey;
import 'panes.dart' show pageKinds, showPanel;
import 'protocol/factory/v1/factory.pb.dart' show MonitorState, ViewNode;
import 'screens.dart' show ScreenOpener;
import 'tasks.dart' show taskKey;
import 'scope.dart';

/// A place in Claktory that an entry elsewhere opens: a calendar's entry,
/// a row of Device activity.
sealed class OpenTarget {
  const OpenTarget();
}

/// A place that belongs to an agent, gone with it.
sealed class AgentTarget extends OpenTarget {
  const AgentTarget(this.agent);

  final String agent;
}

/// [agent]'s conversation.
final class OpenAgent extends AgentTarget {
  const OpenAgent(super.agent);
}

/// Item [item] (#3 is 3) of [agent]'s checklist.
final class OpenItem extends AgentTarget {
  const OpenItem(super.agent, this.item);

  final int item;
}

/// [agent]'s monitor [monitor] (m3 is 3), on the Monitors page.
final class OpenMonitor extends AgentTarget {
  const OpenMonitor(super.agent, this.monitor);

  final int monitor;
}

/// [agent]'s background task [task] ("task-3"), in its Tasks.
final class OpenTask extends AgentTarget {
  const OpenTask(super.agent, this.task);

  final String task;
}

/// [agent]'s conversation at its entry [seq] (0: at its end).
final class OpenEntry extends AgentTarget {
  const OpenEntry(super.agent, this.seq);

  final int seq;
}

/// [agent]'s settings.
final class OpenAgentSettings extends AgentTarget {
  const OpenAgentSettings(super.agent);
}

/// The chat [chat].
final class OpenChat extends OpenTarget {
  const OpenChat(this.chat);

  final String chat;
}

/// Settings → Secrets, at the secret named [name].
final class OpenSecret extends OpenTarget {
  const OpenSecret(this.name);

  final String name;
}

/// Settings → Devices, at the device [device].
final class OpenDevice extends OpenTarget {
  const OpenDevice(this.device);

  final String device;
}

/// A section of Settings, by its id ("secrets", "general"); "apps" is the
/// Marketplace's Apps, "activity" Device activity.
final class OpenSettings extends OpenTarget {
  const OpenSettings(this.section);

  final String section;
}

/// The pipe [pipe].
final class OpenPipe extends OpenTarget {
  const OpenPipe(this.pipe);

  final String pipe;
}

/// The project [project]'s settings.
final class OpenProject extends OpenTarget {
  const OpenProject(this.project);

  final String project;
}

/// The file at [path], in a viewer.
final class OpenFile extends OpenTarget {
  const OpenFile(this.path);

  final String path;
}

/// The app [app], in the Marketplace's Apps.
final class OpenApp extends OpenTarget {
  const OpenApp(this.app);

  final String app;
}

/// Why [target] can't be opened now, in a sentence ("This item was
/// deleted."), or null when it can.
Future<String?> whyGone(Backend backend, OpenTarget target) async {
  if (target is AgentTarget && backend.workspace.agent(target.agent) == null) {
    return 'This agent was deleted.';
  }
  final workspace = backend.workspace.workspace;
  switch (target) {
    case OpenAgent():
      return null;
    case OpenItem(:final agent, :final item):
      final checklist = await backend.getChecklist(agent);
      final found = checklist?.items.any((entry) => entry.id == item) ?? false;
      return found ? null : 'This item was deleted.';
    case OpenMonitor(:final agent, :final monitor):
      final list = await backend.listMonitors(agentId: agent);
      // A cancelled one stays listed for a while, but has nothing to open.
      final found = list.monitors.any(
        (entry) =>
            entry.agentId == agent &&
            entry.monitor.id == monitor &&
            entry.monitor.state != MonitorState.MONITOR_STATE_CANCELLED,
      );
      return found ? null : 'This monitor was cancelled.';
    case OpenTask(:final agent, :final task):
      final tasks = await backend.listTasks(agent);
      final found =
          tasks?.tasks.any(
            (entry) => entry.agentId == agent && entry.id == task,
          ) ??
          false;
      return found ? null : 'This task has ended.';
    case OpenEntry() || OpenAgentSettings() || OpenSettings() || OpenFile():
      return null;
    case OpenChat(:final chat):
      return workspace.chats.any((each) => each.id == chat)
          ? null
          : 'This chat was deleted.';
    case OpenSecret(:final name):
      return workspace.vault.secrets.any((each) => each.name == name)
          ? null
          : 'This secret was deleted.';
    case OpenDevice(:final device):
      return workspace.remote.devices.any((each) => each.id == device)
          ? null
          : 'This device was removed.';
    case OpenPipe(:final pipe):
      return workspace.pipes.any((each) => each.id == pipe)
          ? null
          : 'This pipe was deleted.';
    case OpenProject(:final project):
      return workspace.projects.any((each) => each.id == project)
          ? null
          : 'This project was deleted.';
    case OpenApp(:final app):
      return workspace.apps.any((each) => each.id == app)
          ? null
          : 'This app was uninstalled.';
  }
}

/// Goes to [target]'s place, over whatever page is open. An app's view
/// filling the window closes first, as its Back would, and an iPad's
/// sidebar over the window goes, as for anything chosen there; on a phone
/// a conversation is pushed over what shows, so Back returns to it.
void openTarget(BuildContext context, OpenTarget target) {
  context = closeExpandedApp(context);
  final workbench = WorkbenchScope.maybeOf(context)?..closeOverlay();
  final backend = AppScope.of(context);
  final phone = PhoneRoutes.of(context);
  void point(String key) =>
      backend.highlights.pointedAt.value = (keys: [key], at: clock.now());
  // On an iPad, a pane already in the layout as a tab behind another comes
  // to the front.
  void front(String agentId, bool Function(ViewNode leaf) which) {
    final agent = backend.workspace.agent(agentId);
    if (workbench == null || agent == null) return;
    final leaf = leaves(layoutOf(agent)).where(which).firstOrNull;
    if (leaf != null) workbench.focus(agentId, leaf.id);
  }

  switch (target) {
    case OpenAgent(:final agent):
      if (phone?.pushConversation(agent) ?? false) return;
      front(agent, (leaf) => leaf.leaf.kind == chatKind);
      ScreenOpener.openConversation(context, agent);
    case OpenItem(:final agent, :final item):
      if (phone != null) {
        point('checklist_item:$agent#$item');
        if (phone.pushConversation(agent, panel: 'checklist')) return;
      }
      AppScope.closePage(context);
      fireAndLog(showChecklistItem(backend, agent, item));
    case OpenMonitor(:final agent, :final monitor):
      // Pointed at first, so the page goes to it however it opens.
      point(monitorKey(agent, monitor));
      final selected = backend.workspace.selectedAgent?.id;
      if (selected != null) {
        front(
          selected,
          (leaf) => leaf.leaf.kind == pageKinds[AppPage.monitors],
        );
      }
      if (!AppScope.pageShown(context, AppPage.monitors)) {
        AppScope.openPage(context, AppPage.monitors);
      }
    case OpenTask(:final agent, :final task):
      point(taskKey(agent, task));
      if (phone?.pushConversation(agent, panel: 'tasks') ?? false) return;
      ScreenOpener.openConversation(context, agent);
      if (backend.workspace.agent(agent) case final found?) {
        fireAndLog(showPanel(backend, found, 'tasks'));
      }
    case OpenEntry(:final agent, :final seq):
      if (seq > 0) backend.reveal.reachSeq(agent, seq);
      if (phone?.pushConversation(agent) ?? false) return;
      ScreenOpener.openConversation(context, agent);
    case OpenAgentSettings(:final agent):
      if (backend.workspace.agent(agent) case final found?) {
        showAgentSettings(context, found);
      }
    case OpenChat(:final chat):
      final found = backend.workspace.workspace.chats
          .where((each) => each.id == chat)
          .firstOrNull;
      if (found == null) return;
      openChat(context, found);
      PhoneNavigation.of(context)?.value = true;
    case OpenSecret(:final name):
      AppScope.openSettingsAt(context, 'secrets', setting: 'secret:$name');
    case OpenDevice(:final device):
      AppScope.openSettingsAt(context, 'devices', setting: 'device:$device');
    case OpenSettings(:final section):
      switch (section) {
        case 'apps':
          openAppsTab(context);
        case 'activity':
          AppScope.openSettingsAt(context, 'device-activity');
        default:
          AppScope.openSettingsAt(context, section);
      }
    case OpenPipe(:final pipe):
      final found = backend.workspace.workspace.pipes
          .where((each) => each.id == pipe)
          .firstOrNull;
      if (found == null) return;
      openPipe(context, found);
      PhoneNavigation.of(context)?.value = true;
    case OpenProject(:final project):
      final found = backend.workspace.workspace.projects
          .where((each) => each.id == project)
          .firstOrNull;
      if (found == null) return;
      showModal(
        context,
        (context, close) => ProjectSettingsForm(project: found, close: close),
      );
    case OpenFile(:final path):
      openFile(context, path);
    case OpenApp(:final app):
      openAppsTab(context);
      backend.marketplaceApp.value = app;
  }
}

/// What app views (a calendar's entries) open their places with: provided
/// above them by the window that can go there. None above: they offer no
/// way to open.
class OpenPlace extends InheritedWidget {
  const OpenPlace({
    super.key,
    required this.gone,
    required this.open,
    required super.child,
  });

  /// Why a target can't be opened now ([whyGone]), or null when it can.
  final Future<String?> Function(OpenTarget target) gone;

  /// Goes to a target's place ([openTarget]).
  final void Function(BuildContext context, OpenTarget target) open;

  static OpenPlace? maybeOf(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<OpenPlace>();

  @override
  bool updateShouldNotify(OpenPlace oldWidget) =>
      gone != oldWidget.gone || open != oldWidget.open;
}
