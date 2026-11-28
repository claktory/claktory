import 'package:flutter/widgets.dart';

import 'app_dock.dart' show closeExpandedAppOf, expandedAppOf, openApp;
import 'backend.dart';
import 'identity.dart' show isPhoneLayout;
import 'history.dart';
import 'layout.dart' show isChatOnly, layoutOf, leaves;
import 'needs_you_focus.dart' show focusModeOf, setFocusMode;
import 'panes.dart' show pagePane;
import 'protocol/factory/v1/factory.pb.dart' show ViewNode;
import 'scope.dart';
import 'settings_view.dart' show settingsShownOf;

/// What [root]'s panes show, in a word: their kinds, files and app views,
/// without their sizes or ids.
String panesOf(ViewNode root) => [
  for (final node in leaves(root))
    '${node.leaf.kind}:${node.leaf.path}:${node.leaf.appId}:${node.leaf.view}',
].join('|');

/// The window's places for Back and Forward ([AgentHistory.watch]), read
/// from what it shows and put back the way the person would get there. In
/// the window's overlay, so an app's view opens filling it. Nothing on a
/// phone's layout, which has its own Back.
class WindowPlacesHost extends StatefulWidget {
  const WindowPlacesHost({super.key, required this.child});

  final Widget child;

  @override
  State<WindowPlacesHost> createState() => _WindowPlacesHostState();
}

class _WindowPlacesHostState extends State<WindowPlacesHost>
    implements WindowPlaces {
  AppScope? _scope;
  Listenable? _changes;

  @override
  Listenable get changes => _changes!;

  Backend get _backend => _scope!.backend;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final scope = AppScope.scope(context);
    final phone = isPhoneLayout(context);
    final same =
        identical(scope.history, _scope?.history) &&
        identical(scope.backend, _scope?.backend) &&
        identical(scope.page, _scope?.page);
    if (same && (_changes != null) == !phone) return;
    _scope?.history.unwatch(this);
    _scope = scope;
    _changes = null;
    if (phone) return;
    final backend = scope.backend;
    _changes = Listenable.merge([
      scope.page,
      backend.workspace,
      backend.filesPage,
      settingsShownOf(backend),
      expandedAppOf(backend),
      focusModeOf(backend),
    ]);
    scope.history.watch(this);
  }

  @override
  void dispose() {
    _scope?.history.unwatch(this);
    super.dispose();
  }

  @override
  Place read() {
    final scope = _scope!;
    final backend = scope.backend;
    final store = backend.workspace;
    final workspace = store.workspace;
    final page = scope.page.value;
    final agent = store.selectedAgent;
    final layout = agent == null ? null : layoutOf(agent);
    final settings =
        page == AppPage.settings ||
        (layout != null && pagePane(layout, AppPage.settings) != null);
    final app = expandedAppOf(backend).value;
    return Place(
      page: page,
      agent: workspace.selectedAgentId,
      chat: workspace.selectedChatId,
      pipe: workspace.selectedPipeId,
      project: workspace.focusedProjectId,
      files: page == AppPage.files ? backend.filesPage.value : '',
      panes: layout == null ? '' : panesOf(layout),
      layout: layout,
      settings: settings ? settingsShownOf(backend).value ?? 'profile' : '',
      app: app?.app ?? '',
      view: app?.view ?? '',
      focus: focusModeOf(backend).value,
    );
  }

  @override
  bool live(Place place) {
    final store = _backend.workspace;
    final workspace = store.workspace;
    bool project(String id) =>
        id.isEmpty || workspace.projects.any((p) => p.id == id);
    return (place.agent.isEmpty || store.agent(place.agent) != null) &&
        (place.chat.isEmpty ||
            workspace.chats.any((chat) => chat.id == place.chat)) &&
        (place.pipe.isEmpty ||
            workspace.pipes.any((pipe) => pipe.id == place.pipe)) &&
        project(place.project) &&
        project(place.files) &&
        (place.app.isEmpty || workspace.apps.any((app) => app.id == place.app));
  }

  @override
  void restore(Place place) {
    if (!mounted) return;
    final scope = _scope!;
    final backend = scope.backend;
    final store = backend.workspace;
    final workspace = store.workspace;
    if (focusModeOf(backend).value != place.focus) {
      setFocusMode(backend, place.focus);
    }
    if (place.chat.isNotEmpty) {
      if (workspace.selectedChatId != place.chat) {
        fireAndLog(backend.selectChat(place.chat));
      }
    } else if (place.pipe.isNotEmpty) {
      if (workspace.selectedPipeId != place.pipe) {
        fireAndLog(backend.selectPipe(place.pipe));
      }
    } else if (place.agent.isNotEmpty &&
        (workspace.selectedAgentId != place.agent ||
            workspace.selectedChatId.isNotEmpty ||
            workspace.selectedPipeId.isNotEmpty)) {
      fireAndLog(backend.selectAgent(place.agent));
    }
    if (workspace.focusedProjectId != place.project) {
      fireAndLog(backend.focusProject(place.project));
    }
    final agent = store.agent(place.agent);
    final layout = place.layout;
    if (agent != null &&
        layout != null &&
        panesOf(layoutOf(agent)) != place.panes) {
      fireAndLog(
        backend.setLayout(agent.id, isChatOnly(layout) ? null : layout),
      );
    }
    if (place.page == AppPage.files) backend.filesPage.value = place.files;
    scope.page.value = place.page;
    if (place.settings.isNotEmpty) {
      settingsShownOf(backend).value = place.settings;
      backend.settingsSection.value = place.settings;
    }
    if (place.app.isEmpty) {
      closeExpandedAppOf(backend);
    } else {
      final shown = expandedAppOf(backend).value;
      final app = workspace.apps.where((app) => app.id == place.app);
      if (app.isNotEmpty &&
          (shown?.app != place.app || shown?.view != place.view)) {
        openApp(context, app.first, place.view);
      }
    }
  }

  @override
  Widget build(BuildContext context) => widget.child;
}
