import 'dart:async';
import 'dart:math' as math;

import 'package:clock/clock.dart';

import 'package:flutter/foundation.dart'
    show ValueListenable, defaultTargetPlatform;
import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart' show SchedulerBinding;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'agent_name.dart';
import 'avatar.dart';
import 'backend.dart';
import 'characters/character.dart';
import 'chats.dart'
    show
        ChatGlyph,
        ChatHistory,
        chatActions,
        chatTitle,
        chatWaiting,
        chatsNewestFirst,
        openChat,
        selectedChat,
        startNewChat;
import 'connection.dart';
import 'explorer.dart' show filesShown, openFiles, projectById, shortPath;
import 'panes.dart' show filesPane;
import 'computers.dart'
    show
        ComputerBox,
        computerBoxSays,
        computerBoxState,
        computerConnected,
        computerName,
        computerOf,
        computerStateText,
        homeComputer;
import 'controls.dart';
import 'forms.dart';
import 'highlights.dart';
import 'inbox.dart' show needsYouCount, needsYouLabel, openNeedsYouHistory;
import 'identity.dart';
import 'loopback_forward.dart' show ForwardingsLine;
import 'markdown.dart';
import 'quiet_copies.dart' show quietWaitingAbout, quietWaitingShort;
import 'mobile/drawer.dart' show largeText;
import 'mobile/haptics.dart';
import 'mobile/header.dart';
import 'mobile/metrics.dart';
import 'needs_you_focus.dart' show needsYouIsFocusMode, openFocusMode;
import 'mobile/navigation.dart' show PhoneRoute, PhoneRoutes;
import 'mobile/presentation.dart' show showActions;
import 'kept.dart';
import 'layout.dart' as layout show close;
import 'layout.dart' show layoutOf;
import 'mobile/platform_policy.dart';
import 'rooms/rooms_view.dart';
import 'rooms/rooms.dart' show Rooms, RoomSummary;
import 'people/people_view.dart' show peopleAvailable, showPeople;
import 'phone.dart' show PhoneProjects;
import 'pinned_agents.dart';
import 'pipe_groups.dart';
import 'focus_mode.dart' show focusModeOf, setFocusMode;
import 'primary_key.dart' show primaryIsMeta, primaryPressed;
import 'places_search.dart' show Found, FoundKind, needsYouHistoryPlace;
import 'search_box.dart' show SidebarSearchField;
import 'app_dock.dart' show openApp;
import 'mobile/device.dart' show hardwareKeyboard;
import 'pipe_timeline.dart' show pipeLiaison;
import 'pipes.dart';
import 'project_groups.dart';
import 'protocol/factory/v1/factory.pb.dart' hide Rooms;
import 'scope.dart';
import 'settings_view.dart' show versionLabel;
import 'state.dart' show isAdminAgent;
import 'update.dart' show UpdateFootBox;
import 'usage.dart';
import 'usage_wait.dart';
import 'waiting.dart' show NeedsYouMark, waitingIn, waitingLabel;
import 'team_activity.dart';
import 'tell_rivet.dart';
import 'visible_codes.dart' show nameInText;

/// The workspace's own agents, then projects with their agents nested under
/// them. Agents can be dragged between the workspace and projects. With a
/// project focused, it shows only that project.
class Sidebar extends StatelessWidget {
  const Sidebar({super.key, this.width = sidebarWidth});

  /// The whole screen's width on a phone.
  final double width;

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.scope(context);
    final backend = scope.backend;
    final palette = Palette.of(context);
    // On a phone it's the drawer's tree, which draws its own edge.
    final phone = isPhoneLayout(context);
    final sidebar = DecoratedBox(
      decoration: BoxDecoration(
        color: palette.sidebar,
        border: phone
            ? null
            : Border(right: BorderSide(color: palette.hairline)),
      ),
      child: SizedBox(
        width: width,
        child: ListenableBuilder(
          listenable: Listenable.merge([
            backend.workspace,
            backend.connected,
            backend.reconnecting,
            backend.refused,
            scope.page,
          ]),
          builder: (context, _) {
            final workspace = backend.workspace.workspace;
            final page = scope.page.value;
            // An agent's row isn't selected while a pipe shows instead.
            final selected =
                page == AppPage.agent &&
                    selectedPipe(workspace) == null &&
                    selectedChat(workspace) == null
                ? workspace.selectedAgentId
                : '';
            Project? focused;
            for (final project in workspace.projects) {
              if (project.id == workspace.focusedProjectId &&
                  !phoneShowsAllProjects(context)) {
                focused = project;
              }
            }
            // Rivet stays reachable in a focused project, since it's the
            // one who changes the project for the person.
            final rivet = rivetIn(workspace);
            final rivetBeside =
                focused != null &&
                    rivet != null &&
                    isAdminAgent(rivet) &&
                    rivet.projectId != focused.id
                ? rivet
                : null;
            // The agents the person pinned under Rivet, from any project.
            final pins = pinnedAgents(workspace);
            final pinIds = {for (final agent in pins) agent.id};
            // Above both sections, where they don't scroll away (on a
            // Mac, while they take no more than a third of it): what waits
            // for the person, and the workspace's agents (Rivet), or Rivet
            // beside a focused project, then the pins.
            final topAgents = focused == null
                ? backend.workspace.agentsIn('')
                : [?rivetBeside];
            final top = <Widget>[
              // Search, always in sight above everything else; a phone's
              // drawer has its own field.
              if (!phone) ...[
                const SidebarSearchField(),
                const SizedBox(height: Space.s),
              ],
              // Everything that waits for the person in one place, on a
              // Mac and in a phone's drawer alike, always there: a badge
              // while a request waits, none for an item no one has asked
              // about yet, and with nothing at all, its way to History.
              _NeedsYouRow(
                count: needsYouCount(workspace),
                quiet: workspace.unaskedItems.isEmpty,
              ),
              SizedBox(height: phone ? Space.m : Space.s),
              if (topAgents.isNotEmpty)
                _Place(
                  projectId: focused == null ? '' : rivetBeside!.projectId,
                  header: null,
                  agents: topAgents,
                  selectedAgentId: selected,
                ),
              if (pins.isNotEmpty)
                _Pins(
                  pins: pins,
                  selectedAgentId: selected,
                  // In line with the agents above them.
                  gutter:
                      !phone &&
                      topAgents.any(
                        (agent) => topAgents.any(
                          (other) => other.parentId == agent.id,
                        ),
                      ),
                ),
              if (topAgents.isNotEmpty || pins.isNotEmpty)
                SizedBox(height: focused == null ? Space.l : Space.s),
            ];
            final projectRows = projectRowsOf(workspace);
            // A project's place in its group or among those in none: it
            // moves within them, and into another by a drop there.
            Widget slot(Project project, List<Project> section) => _ProjectSlot(
              key: ValueKey('project-slot/${project.id}'),
              project: project,
              order: [for (final p in workspace.projects) p.id],
              shown: [for (final p in section) p.id],
              place: (header) => _Place(
                projectId: project.id,
                header: header,
                collapsed: project.collapsed,
                folders: project.folders,
                projectName: project.name,
                agents: backend.workspace.agentsIn(project.id),
                selectedAgentId: selected,
                // On a phone, a small step, so the left edge isn't
                // spent on depth.
                indent: phone ? Space.s : Space.l,
              ),
            );
            final projects = <Widget>[
              if (focused != null) ...[
                // What's out of sight elsewhere glows here: not Rivet
                // beside it, nor the pins while they stay in sight.
                Builder(
                  builder: (context) {
                    final shown = {
                      ?rivetBeside?.id,
                      if (_pinsStay(context)) ...pinIds,
                    };
                    return Glow(
                      store: backend.highlights,
                      matches: (key) =>
                          _elsewhere(key, workspace, focused!.id, shown: shown),
                      child: _QuietRow(
                        label: '‹ All projects',
                        waiting: waitingIn([
                          for (final agent in workspace.agents)
                            if (agent.projectId != focused!.id &&
                                !shown.contains(agent.id) &&
                                archivedProjectOf(workspace, agent) == null)
                              agent,
                        ]),
                        onTap: () {
                          AppScope.scope(context).history.clear();
                          fireAndLog(backend.focusProject(''));
                        },
                      ),
                    );
                  },
                ),
                const SizedBox(height: Space.s),
                _Place(
                  projectId: focused.id,
                  header: _ProjectHeading(project: focused),
                  folders: focused.folders,
                  projectName: focused.name,
                  agents: backend.workspace.agentsIn(focused.id),
                  selectedAgentId: selected,
                ),
              ] else ...[
                // The groups, each with its projects, then the projects in
                // none.
                for (final (group, inIt) in projectRows.groups)
                  _ProjectGroupRow(
                    key: ValueKey('project-group/${group.id}'),
                    group: group,
                    projects: inIt,
                    groups: [for (final row in projectRows.groups) row.$1.id],
                    slot: (project) => slot(project, inIt),
                  ),
                for (final project in projectRows.loose)
                  slot(project, projectRows.loose),
                // Out of the way, and back with a click.
                if (workspace.projects.any((p) => p.archived))
                  _Archived(
                    projects: [
                      for (final project in workspace.projects)
                        if (project.archived) project,
                    ],
                  ),
              ],
            ];
            final chats = chatsNewestFirst(workspace);
            // The person's own chats, beside the projects.
            final openChat = page == AppPage.agent
                ? workspace.selectedChatId
                : '';
            final chatRows = Kept(
              inputs: [chats, openChat],
              builder: (_) => _Chats(chats: chats, selectedId: openChat),
            );
            // Each heading the same while what it shows is.
            final projectCount = workspace.projects
                .where((p) => !p.archived)
                .length;
            final inProjects = [
              for (final agent in workspace.agents)
                if (agent.projectId.isNotEmpty &&
                    archivedProjectOf(workspace, agent) == null)
                  agent,
            ];
            final projectsWaiting = waitingIn(inProjects);
            // Folded, it leaves out the pins while they stay in sight.
            final unpinnedWaiting = waitingIn([
              for (final agent in inProjects)
                if (!pinIds.contains(agent.id)) agent,
            ]);
            final projectsHeading = Kept(
              inputs: [
                workspace.projectsCollapsed,
                projectCount,
                projectsWaiting,
                unpinnedWaiting,
              ],
              builder: (context) => _SectionHeading(
                label: 'Projects',
                open: !workspace.projectsCollapsed,
                count: projectCount,
                waiting: _pinsStay(context) ? unpinnedWaiting : projectsWaiting,
                onToggle: () => fireAndLog(
                  backend.updateSettings(
                    UpdateSettings(
                      projectsCollapsed: !workspace.projectsCollapsed,
                    ),
                  ),
                ),
                trailing: [const _ProjectsAdd()],
              ),
            );
            final chatsWaiting = chats.fold(
              0,
              (sum, chat) => sum + chatWaiting(chat),
            );
            final chatsHeading = Kept(
              inputs: [workspace.chatsCollapsed, chats.length, chatsWaiting],
              builder: (context) => _SectionHeading(
                label: 'Chats',
                open: !workspace.chatsCollapsed,
                count: chats.length,
                waiting: chatsWaiting,
                onToggle: () => fireAndLog(
                  backend.updateSettings(
                    UpdateSettings(chatsCollapsed: !workspace.chatsCollapsed),
                  ),
                ),
                trailing: [
                  _QuietPlus(
                    tip: 'New chat',
                    onTap: () => _Chats.startNew(context),
                  ),
                ],
              ),
            );
            // The person's groups, where this Claktory has a rooms host.
            final rooms = roomsOf(backend);
            final groupsHeading = rooms == null
                ? null
                : _GroupsHeading(rooms: rooms);
            final groupRows = rooms == null
                ? null
                : [_Groups(rooms: rooms, page: page)];
            const inset = EdgeInsets.symmetric(horizontal: Space.s);
            // Given only the message app: the sidebar is Groups alone.
            if (rooms != null && messageAppOnlyFor(backend)) {
              final groups = <Widget>[groupsHeading!, ...groupRows!];
              if (phone) {
                return CustomScrollView(
                  slivers: [
                    SliverPadding(
                      padding: inset,
                      sliver: SliverList.list(children: groups),
                    ),
                  ],
                );
              }
              return _ListOverFooter(
                list: ListView(padding: inset, children: groups),
                footer: _Footer(
                  workspace: workspace,
                  connected: backend.connected.value,
                  canAddProvider: _canAddProvider(backend, workspace),
                  page: page,
                ),
              );
            }
            if (phone) {
              // One list, as iOS has it: each section's heading stays at
              // the top while its section is in view.
              return CustomScrollView(
                slivers: [
                  SliverPadding(
                    padding: inset,
                    sliver: SliverList.list(children: top),
                  ),
                  _phoneSection(
                    context,
                    projectsHeading,
                    workspace.projectsCollapsed ? null : projects,
                  ),
                  _phoneSection(
                    context,
                    chatsHeading,
                    workspace.chatsCollapsed ? null : [chatRows],
                  ),
                  if (groupsHeading != null)
                    _phoneSection(context, groupsHeading, groupRows),
                  SliverPadding(
                    padding: const EdgeInsets.fromLTRB(
                      Space.s,
                      0,
                      Space.s,
                      Space.m,
                    ),
                    sliver: SliverToBoxAdapter(
                      child: _PhoneFooter(
                        workspace: workspace,
                        canAddProvider: _canAddProvider(backend, workspace),
                      ),
                    ),
                  ),
                ],
              );
            }
            return _ListOverFooter(
              list: FocusTraversalGroup(
                child: LayoutBuilder(
                  builder: (context, box) {
                    return _Sections(
                      height: box.maxHeight,
                      top: top,
                      projectsHeading: projectsHeading,
                      projects: workspace.projectsCollapsed ? null : projects,
                      chatsHeading: chatsHeading,
                      chats: workspace.chatsCollapsed ? null : [chatRows],
                      groupsHeading: groupsHeading,
                      groups: groupRows,
                    );
                  },
                ),
              ),
              footer: _Footer(
                workspace: workspace,
                connected: backend.connected.value,
                canAddProvider: _canAddProvider(backend, workspace),
                page: page,
              ),
            );
          },
        ),
      ),
    );
    // ⌘1 to ⌘9 open the pins and ⌘Z undoes a move on a Mac, with Ctrl on
    // Windows and Linux; an iPad lists them in its own commands.
    return switch (defaultTargetPlatform) {
      TargetPlatform.macOS ||
      TargetPlatform.windows ||
      TargetPlatform.linux => _PinKeys(child: sidebar),
      _ => sidebar,
    };
  }
}

/// ⌘1 to ⌘9 open the pins' conversations in order, as Messages does its
/// pinned conversations: wherever the keys are, a field's or nothing's,
/// but not under a dialog or a page opened over the window. ⌘Z undoes a
/// move in the sidebar while it's offered; ⌘, opens Settings. Ctrl for ⌘
/// on Windows and Linux.
class _PinKeys extends StatefulWidget {
  const _PinKeys({required this.child});

  final Widget child;

  @override
  State<_PinKeys> createState() => _PinKeysState();
}

class _PinKeysState extends State<_PinKeys> {
  static const _digits = [
    LogicalKeyboardKey.digit1,
    LogicalKeyboardKey.digit2,
    LogicalKeyboardKey.digit3,
    LogicalKeyboardKey.digit4,
    LogicalKeyboardKey.digit5,
    LogicalKeyboardKey.digit6,
    LogicalKeyboardKey.digit7,
    LogicalKeyboardKey.digit8,
    LogicalKeyboardKey.digit9,
  ];

  @override
  void initState() {
    super.initState();
    HardwareKeyboard.instance.addHandler(_key);
  }

  @override
  void dispose() {
    HardwareKeyboard.instance.removeHandler(_key);
    super.dispose();
  }

  bool _key(KeyEvent event) {
    if (event is! KeyDownEvent) return false;
    final keys = HardwareKeyboard.instance;
    // This system's own modifier: ⌘ on a Mac, Ctrl on Windows and Linux.
    if (!primaryPressed ||
        keys.isShiftPressed ||
        keys.isAltPressed ||
        (primaryIsMeta ? keys.isControlPressed : keys.isMetaPressed)) {
      return false;
    }
    if (event.logicalKey == LogicalKeyboardKey.keyZ) return _undoMove();
    if (event.logicalKey == LogicalKeyboardKey.comma) {
      if (!mounted || modalOpen) return false;
      if (ModalRoute.of(context)?.isCurrent == false) return false;
      // Out of focus mode first, as the Mac's Settings… menu item does.
      final backend = AppScope.of(context);
      if (focusModeOf(backend).value) setFocusMode(backend, false);
      AppScope.openPage(context, AppPage.settings);
      return true;
    }
    final at = _digits.indexOf(event.logicalKey);
    if (at < 0 || !mounted) return false;
    if (ModalRoute.of(context)?.isCurrent == false) return false;
    final pins = pinnedAgents(AppScope.of(context).workspace.workspace);
    if (at >= pins.length) return false;
    openPinned(context, pins[at].id);
    return true;
  }

  /// ⌘Z undoes a move while its row offers Undo, unless a text field has
  /// the keys: its own undo comes first.
  bool _undoMove() {
    final move = _move.value;
    if (!mounted || move == null || !move.live) return false;
    if (move.backend != AppScope.of(context)) return false;
    if (ModalRoute.of(context)?.isCurrent == false) return false;
    final focused = FocusManager.instance.primaryFocus?.context;
    if (focused != null &&
        (focused.widget is EditableText ||
            focused.findAncestorWidgetOfExactType<EditableText>() != null)) {
      return false;
    }
    undoSidebarMove(context);
    return true;
  }

  @override
  Widget build(BuildContext context) => widget.child;
}

/// Opens [agent]'s conversation: at what waits for the person if it's
/// news, or with [reach] (its needs-you mark), however far back. On a
/// phone the drawer closes on it, and the phone taps.
void _selectAgent(BuildContext context, Agent agent, {bool reach = false}) {
  final backend = AppScope.of(context);
  AppScope.closePage(context);
  fireAndLog(() async {
    await backend.selectAgent(agent.id);
    // Its conversation is here now: it opens at what waits for the
    // person, if anything does.
    final now = backend.workspace.agent(agent.id);
    if (now == null) return;
    if (reach) {
      backend.reveal.reach(now);
    } else {
      backend.reveal.oldestWaiting(now);
    }
  }());
  _toConversation(context);
}

/// Opens what Search found, as Return or a tap on it does: an agent's
/// conversation, the agent revealed and selected in the tree, a project
/// shown open in the tree, a pipe, a chat, an app's view, or Settings at
/// the row a result names. An agent's or a chat's message box takes the
/// cursor where [focusComposer] says, by default where a keyboard is
/// (a computer, an iPad with one attached), so a touch screen's keyboard
/// doesn't jump up. Nothing is sent.
void openFound(BuildContext context, Found found, {bool? focusComposer}) {
  final scope = AppScope.scope(context);
  final focus =
      focusComposer ?? (!touchFirst(context) || hardwareKeyboard.value);
  switch (found.item) {
    case final Agent agent:
      _revealAgent(context, agent);
      _selectAgent(context, agent);
      if (focus) scope.drafts.focusBox(agent.id);
    case final Project project:
      _showProject(context, project);
    case final Pipe pipe:
      _selectPipe(context, pipe);
    case final Chat chat:
      openChat(context, chat);
      if (focus) scope.drafts.focusBox('chat:${chat.id}');
      _toConversation(context);
    case final AppInfo app:
      openApp(context, app, found.id.split('/').last);
    case _ when found.kind == FoundKind.settings:
      AppScope.openSettingsAt(context, found.section, setting: found.setting);
    case _ when found.kind == FoundKind.needsYou:
      found.id == needsYouHistoryPlace
          ? openNeedsYouHistory(context)
          : AppScope.openPage(context, AppPage.inbox);
  }
}

/// [agent]'s place in the tree, opened: out of a focused project it
/// isn't in, its project, its group and the Projects section unfolded.
void _revealAgent(BuildContext context, Agent agent) {
  final backend = AppScope.of(context);
  final workspace = backend.workspace.workspace;
  final focused = workspace.focusedProjectId;
  final pinned = pinnedAgents(workspace).any((pin) => pin.id == agent.id);
  if (focused.isNotEmpty &&
      agent.projectId != focused &&
      agent.projectId.isNotEmpty &&
      !pinned) {
    fireAndLog(backend.focusProject(''));
  }
  if (projectById(workspace, agent.projectId) case final project?) {
    _unfold(backend, workspace, project);
  }
}

/// Unfolds the Projects section, [project]'s group and [project].
void _unfold(Backend backend, Workspace workspace, Project project) {
  if (workspace.projectsCollapsed) {
    fireAndLog(
      backend.updateSettings(UpdateSettings(projectsCollapsed: false)),
    );
  }
  final group = projectGroupOf(workspace, project);
  if (group != null && group.collapsed) {
    fireAndLog(backend.setProjectGroupCollapsed(group.id, false));
  }
  if (project.collapsed) {
    fireAndLog(backend.setProjectCollapsed(project.id, false));
  }
}

/// Opens [pipe] in place of the conversation, as [_selectAgent] does an
/// agent's.
void _selectPipe(BuildContext context, Pipe pipe) {
  openPipe(context, pipe);
  _toConversation(context);
}

/// On a phone, what was chosen comes to the front: the drawer closes and
/// pages pushed go.
void _toConversation(BuildContext context) {
  final front = PhoneNavigation.of(context);
  if (front == null) return;
  unawaited(Haptics.selection());
  front.value = true;
}

/// Whether [key] is something outside the focused project [projectId]:
/// another project, its folders and agents, or the workspace's agents,
/// except the agents [shown] beside it (Rivet, and the pins in sight).
bool _elsewhere(
  String key,
  Workspace workspace,
  String projectId, {
  Set<String> shown = const {},
}) {
  if (key.startsWith('project:')) return key != 'project:$projectId';
  if (key.startsWith('folder:')) return !key.startsWith('folder:$projectId/');
  final others = {
    for (final agent in workspace.agents)
      if (agent.projectId != projectId &&
          !shown.contains(agent.id) &&
          archivedProjectOf(workspace, agent) == null)
        agent.id,
  };
  return matchesAgents(key, others);
}

/// The sidebar's two sections, Projects and Chats, on a Mac or an iPad:
/// [top] stays above them, and each section's heading always shows,
/// however many projects or chats there are. Open, Projects takes what it
/// needs and scrolls past the rest of the room; Chats under it takes what
/// it needs up to 40% of the sidebar (room for three rows at least), and
/// scrolls past that. A folded section is only its heading. Null [projects]
/// or [chats] is folded.
class _Sections extends StatefulWidget {
  const _Sections({
    required this.height,
    required this.top,
    required this.projectsHeading,
    required this.projects,
    required this.chatsHeading,
    required this.chats,
    this.groupsHeading,
    this.groups,
  });

  final double height;
  final List<Widget> top;
  final Widget projectsHeading;
  final List<Widget>? projects;
  final Widget chatsHeading;
  final List<Widget>? chats;

  /// Groups under Chats, where this Claktory has a rooms host.
  final Widget? groupsHeading;
  final List<Widget>? groups;

  @override
  State<_Sections> createState() => _SectionsState();
}

/// When [top] and the headings alone are taller than the room (an iPad's
/// largest text in a short window), or leave an open section less than
/// three rows (an Android tablet on its side, a Mac window pulled short),
/// the sections can't keep their headings in view and their rows too:
/// then they scroll as one list, all of it a scroll away, rather than
/// spilling or showing an open section with no room for its rows.
class _SectionsState extends State<_Sections> {
  static const _inset = EdgeInsets.symmetric(horizontal: Space.s);

  /// The height the sections took when they last didn't fit, for what
  /// [_neededFor] says they held; null while they fit.
  double? _needed;
  Object? _neededFor;

  /// How tall [_Sections.top] last was: past a third of the sidebar (Rivet
  /// and many pins), it scrolls with the projects instead of staying put.
  double _topHeight = 0;

  bool get _topScrolls => _topHeight > widget.height / 3;

  /// What the sections measured while an agent was dragged, applied once
  /// it's let go: laid out again mid-drag (the dragged row's gap changing
  /// the top's height), the rows would be built anew and the drag lost
  /// with its end, and the menu a hold opens (an iPad at AX5).
  double? _heldTop;
  double? _heldNeeded;

  /// Rivet and the pins keep their rows (and a drag one of them holds)
  /// when the sections change how they're laid out: staying put, scrolling
  /// with the projects, or one list (a hold's drag lost, an iPad at AX5).
  final _topKey = GlobalKey(debugLabel: 'sidebar top');

  @override
  void initState() {
    super.initState();
    sidebarDragging.addListener(_dragged);
    _revealing.addListener(_revealChanged);
  }

  @override
  void dispose() {
    sidebarDragging.removeListener(_dragged);
    _revealing.removeListener(_revealChanged);
    super.dispose();
  }

  void _dragged() {
    if (sidebarDragging.value || !mounted) return;
    final top = _heldTop;
    final needed = _heldNeeded;
    _heldTop = null;
    _heldNeeded = null;
    if (top == null && needed == null) return;
    setState(() {
      if (top != null) _topHeight = top;
      if (needed != null) _needed = needed;
    });
  }

  /// While [revealInTree] looks for a row: every row is built, so it's
  /// there to scroll to however far down; else the lists' own default.
  ScrollCacheExtent? get _cache =>
      _revealing.value == null ? null : const ScrollCacheExtent.pixels(1e6);

  void _revealChanged() {
    if (mounted) setState(() {});
  }

  @override
  Widget build(BuildContext context) {
    final sections = _sections(context);
    // Folded rows leave out the pins only while they can't scroll away.
    return _PinsInSight(stay: !_topScrolls && _needed == null, child: sections);
  }

  Widget _measured(Widget top) => _SizeReport(
    onSize: (size) {
      if (!mounted || (size.height - _topHeight).abs() <= 0.5) return;
      if (sidebarDragging.value) {
        _heldTop = size.height;
        return;
      }
      setState(() => _topHeight = size.height);
    },
    child: top,
  );

  Widget _sections(BuildContext context) {
    final projects = widget.projects;
    final chats = widget.chats;
    // What they take changes with the text's size and what's fixed.
    final holding = (
      MediaQuery.textScalerOf(context).scale(100),
      widget.top.length,
      projects == null,
      chats == null,
    );
    if (holding != _neededFor) {
      _neededFor = holding;
      _needed = null;
    }
    final top = widget.top.isEmpty
        ? null
        : Padding(
            padding: _inset,
            child: _measured(
              Column(
                key: _topKey,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: widget.top,
              ),
            ),
          );
    if (_needed case final needed? when widget.height < needed) {
      return ListView(
        key: const ValueKey('sidebar-one-list'),
        scrollCacheExtent: _cache,
        padding: const EdgeInsets.only(bottom: Space.m),
        children: [
          ?top,
          Padding(padding: _inset, child: widget.projectsHeading),
          for (final row in projects ?? const <Widget>[])
            Padding(padding: _inset, child: row),
          Padding(
            padding: _inset.copyWith(top: Space.s),
            child: widget.chatsHeading,
          ),
          for (final row in chats ?? const <Widget>[])
            Padding(padding: _inset, child: row),
          ..._groupsTail(),
        ],
      );
    }
    // An open list keeps room for three rows, or the sections become one
    // list.
    final least =
        3 * MediaQuery.textScalerOf(context).scale(Metrics.of(context).target);
    Widget list(List<Widget> children, {double bottom = 0}) => ListView(
      shrinkWrap: true,
      scrollCacheExtent: _cache,
      padding: _inset.copyWith(bottom: bottom),
      children: children,
    );
    // Taller than a third of the sidebar, Rivet and the pins scroll with
    // the projects, above their heading.
    if (_topScrolls && top != null) {
      return _FitColumn(
        // Rivet and the pins above the projects leave the room for them.
        least: _topHeight + Metrics.of(context).target + least,
        onOverflow: (needed) {
          if (!mounted || needed == _needed) return;
          if (sidebarDragging.value) {
            _heldNeeded = needed;
            return;
          }
          setState(() => _needed = needed);
        },
        children: [
          Flexible(
            child: ListView(
              shrinkWrap: true,
              scrollCacheExtent: _cache,
              children: [
                top,
                Padding(padding: _inset, child: widget.projectsHeading),
                for (final row in projects ?? const <Widget>[])
                  Padding(padding: _inset, child: row),
              ],
            ),
          ),
          Padding(
            padding: _inset.copyWith(top: Space.s),
            child: widget.chatsHeading,
          ),
          if (chats != null)
            ConstrainedBox(
              constraints: BoxConstraints(
                maxHeight: math.max(widget.height * 0.4, 3 * 28.0 + Space.m),
              ),
              child: list(chats, bottom: Space.m),
            ),
          ..._groupsTail(),
        ],
      );
    }
    return _FitColumn(
      least: least,
      onOverflow: (needed) {
        if (!mounted || needed == _needed) return;
        if (sidebarDragging.value) {
          _heldNeeded = needed;
          return;
        }
        setState(() => _needed = needed);
      },
      children: [
        ?top,
        Padding(padding: _inset, child: widget.projectsHeading),
        if (projects != null) Flexible(child: list(projects)),
        Padding(
          padding: _inset.copyWith(top: Space.s),
          child: widget.chatsHeading,
        ),
        if (chats != null)
          if (projects == null)
            Flexible(child: list(chats, bottom: Space.m))
          else
            ConstrainedBox(
              constraints: BoxConstraints(
                maxHeight: math.max(widget.height * 0.4, 3 * 28.0 + Space.m),
              ),
              child: list(chats, bottom: Space.m),
            ),
        ..._groupsTail(),
      ],
    );
  }

  /// Groups' heading and rows, under Chats.
  List<Widget> _groupsTail() => [
    if (widget.groupsHeading case final heading?)
      Padding(
        padding: _inset.copyWith(top: Space.s),
        child: heading,
      ),
    for (final row in widget.groups ?? const <Widget>[])
      Padding(
        padding: _inset.copyWith(bottom: Space.s),
        child: row,
      ),
  ];
}

/// Whether the top group (Rivet and the pins) stays put above the
/// projects ([_Sections]): then folded rows don't count the pins again,
/// since they're in sight. Where it
/// scrolls with the rest (always on a phone) they count them.
class _PinsInSight extends InheritedWidget {
  const _PinsInSight({required this.stay, required super.child});

  final bool stay;

  @override
  bool updateShouldNotify(_PinsInSight old) => stay != old.stay;
}

/// Whether folded rows here leave out the pinned agents ([_PinsInSight]).
bool _pinsStay(BuildContext context) =>
    context.dependOnInheritedWidgetOfExactType<_PinsInSight>()?.stay ?? false;

/// Says [child]'s size after each layout that changed it, once the frame
/// is done.
class _SizeReport extends SingleChildRenderObjectWidget {
  const _SizeReport({required this.onSize, super.child});

  final ValueChanged<Size> onSize;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderSizeReport(onSize);

  @override
  void updateRenderObject(
    BuildContext context,
    covariant _RenderSizeReport renderObject,
  ) => renderObject.onSize = onSize;
}

class _RenderSizeReport extends RenderProxyBox {
  _RenderSizeReport(this.onSize);

  ValueChanged<Size> onSize;
  Size? _said;

  @override
  void performLayout() {
    super.performLayout();
    if (size == _said) return;
    _said = size;
    final report = onSize;
    final now = size;
    SchedulerBinding.instance.addPostFrameCallback((_) => report(now));
  }
}

/// A stretched column that says, after laying out, when its children
/// took more than its height ([onOverflow], with what they took, once the
/// frame is done), and clips them meanwhile rather than spilling.
class _FitColumn extends Flex {
  const _FitColumn({
    required this.least,
    required this.onOverflow,
    super.children,
  }) : super(
         direction: Axis.vertical,
         crossAxisAlignment: CrossAxisAlignment.stretch,
       );

  /// What a flexible child needs to be of use (a few rows of a list):
  /// left less while it takes all it's given, it counts as not fitting.
  final double least;

  final ValueChanged<double> onOverflow;

  @override
  RenderFlex createRenderObject(BuildContext context) => _RenderFitColumn(
    least,
    onOverflow: onOverflow,
    textDirection: getEffectiveTextDirection(context),
  );

  @override
  void updateRenderObject(BuildContext context, RenderFlex renderObject) {
    super.updateRenderObject(context, renderObject);
    (renderObject as _RenderFitColumn)
      ..least = least
      ..onOverflow = onOverflow;
  }
}

class _RenderFitColumn extends RenderFlex {
  _RenderFitColumn(this._least, {required this.onOverflow, super.textDirection})
    : super(
        direction: Axis.vertical,
        crossAxisAlignment: CrossAxisAlignment.stretch,
      );

  double _least;
  set least(double value) {
    if (value == _least) return;
    _least = value;
    markNeedsLayout();
  }

  ValueChanged<double> onOverflow;
  var _overflows = false;

  @override
  void performLayout() {
    super.performLayout();
    var taken = 0.0;
    var fixed = 0.0;
    var flex = 0;
    for (var child = firstChild; child != null; child = childAfter(child)) {
      taken += child.size.height;
      final own = (child.parentData! as FlexParentData).flex ?? 0;
      if (own > 0) {
        flex += own;
      } else {
        fixed += child.size.height;
      }
    }
    // A flexible child given less than it needs, all of which it took,
    // was starved by the rest: an open list with no room for its rows.
    final free = math.max(0.0, size.height - fixed);
    for (var child = firstChild; child != null; child = childAfter(child)) {
      final own = (child.parentData! as FlexParentData).flex ?? 0;
      if (own == 0) continue;
      final given = free * own / flex;
      if (given < _least && child.size.height >= given - 0.5) {
        taken += _least - child.size.height;
      }
    }
    _overflows = taken > size.height + 0.5;
    if (_overflows) {
      final report = onOverflow;
      SchedulerBinding.instance.addPostFrameCallback((_) => report(taken));
    }
  }

  @override
  void paint(PaintingContext context, Offset offset) {
    if (!_overflows) return super.paint(context, offset);
    _clip.layer = context.pushClipRect(
      needsCompositing,
      offset,
      Offset.zero & size,
      defaultPaint,
      oldLayer: _clip.layer,
    );
  }

  final _clip = LayerHandle<ClipRectLayer>();

  @override
  void dispose() {
    _clip.layer = null;
    super.dispose();
  }
}

/// A section of the phone's drawer: its [heading], which stays at the top
/// while the section is in view, over its [rows] (null when folded).
Widget _phoneSection(
  BuildContext context,
  Widget heading,
  List<Widget>? rows,
) => SliverMainAxisGroup(
  slivers: [
    PinnedHeaderSliver(
      child: ColoredBox(
        color: Palette.of(context).sidebar,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: Space.s),
          child: heading,
        ),
      ),
    ),
    if (rows != null)
      SliverPadding(
        padding: const EdgeInsets.fromLTRB(Space.s, 0, Space.s, Space.s),
        sliver: SliverList.list(children: rows),
      ),
  ],
);

/// A section's heading, Projects or Chats: a chevron that turns, the
/// section's name in caption, and its [trailing] "+". A tap folds the
/// section or opens it; folded, it says how many it holds and whether any
/// waits for the person. Open or folded is the backend's, the same on
/// every device.
class _SectionHeading extends StatelessWidget {
  const _SectionHeading({
    required this.label,
    required this.open,
    required this.count,
    required this.waiting,
    required this.onToggle,
    required this.trailing,
  });

  final String label;
  final bool open;

  /// How many it holds, said while folded.
  final int count;

  /// How many things in it wait for the person's answer, marked while
  /// folded.
  final int waiting;
  final VoidCallback onToggle;

  /// At its end, each straight in its row, so a finger's target around
  /// one reaches the row's whole height.
  final List<Widget> trailing;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return _Row(
      onTap: onToggle,
      builder: (context, hovered) {
        final color = hovered ? palette.textMuted : palette.textFaint;
        return Row(
          children: [
            Expanded(
              // Said by the row itself, one element its whole height;
              // its "+" an element of its own.
              child: Semantics(
                header: true,
                button: true,
                expanded: open,
                label: label,
                value: open || count == 0 ? null : '$count',
                child: ExcludeSemantics(
                  child: Row(
                    children: [
                      SizedBox(
                        width: _disclosureWidth(
                          context,
                          small: Space.m + 2 + 10 * (_growth(context, 10) - 1),
                        ),
                        child: Align(
                          alignment: Alignment.centerLeft,
                          child: AnimatedRotation(
                            turns: open ? 0.25 : 0,
                            duration: Motion.fast,
                            curve: Curves.easeOut,
                            child: _disclosure(context, color),
                          ),
                        ),
                      ),
                      Flexible(
                        child: Text(
                          label,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TypeScale.of(context).caption.copyWith(
                            color: color,
                            fontWeight: FontWeight.w500,
                          ),
                        ),
                      ),
                      if (!open && count > 0)
                        Padding(
                          padding: const EdgeInsets.only(left: Space.s),
                          child: Text(
                            '$count',
                            style: TypeScale.of(context).caption
                                .copyWith(color: palette.textFaint),
                          ),
                        ),
                    ],
                  ),
                ),
              ),
            ),
            if (!open && waiting > 0)
              _needsYou(waitingLabel(label, waiting), waiting),
            ...trailing,
          ],
        );
      },
    );
  }
}

/// Hands setting something up to Rivet, the admin agent, which can tailor
/// it (prompts, models, extensions) to what the person asks: Rivet's
/// conversation opens with [starter] in its message box, for the person to
/// finish and send. Without a Rivet that can act now (none, no model, or
/// paused on a usage limit) it opens [fallback], the form that sets it up
/// directly, so it's never a dead end; a paused Rivet's form says so at
/// its top.
void askRivetOrForm(
  BuildContext context,
  String starter,
  Widget Function(BuildContext context, VoidCallback close) fallback,
) {
  final rivet = rivetIn(AppScope.of(context).workspace.workspace);
  final paused = rivet == null ? '' : usageWaitLine(rivet);
  if (paused.isEmpty && askRivet(context, starter)) {
    // On a phone, Rivet's conversation comes to the front, the words
    // waiting in its message box.
    _toConversation(context);
    return;
  }
  if (rivet == null || paused.isEmpty || !rivet.modelAvailable) {
    unawaited(showModal(context, fallback));
    return;
  }
  unawaited(
    showModal(
      context,
      (context, close) => FormNote(
        note: _RivetPaused(
          rivet: rivet,
          wait: paused,
          resume: () {
            close();
            if (askRivet(context, starter)) _toConversation(context);
          },
        ),
        child: fallback(context, close),
      ),
    ),
  );
}

/// "Rivet is paused until your Claude limit resets. Set it up here
/// instead.", at the top of the form a "+" opens while Rivet waits; with
/// Continue on another provider when its wait offers one, which then asks
/// Rivet after all.
class _RivetPaused extends StatefulWidget {
  const _RivetPaused({
    required this.rivet,
    required this.wait,
    required this.resume,
  });

  final Agent rivet;
  final String wait;
  final VoidCallback resume;

  @override
  State<_RivetPaused> createState() => _RivetPausedState();
}

class _RivetPausedState extends State<_RivetPaused> {
  var _busy = false;
  String? _error;

  Future<void> _continue(UsageWaitOptions options) async {
    var sent = false;
    final refusal = await continueOnAlternative(
      context,
      waiting: widget.rivet.id,
      options: options,
      onSending: () => setState(() {
        sent = true;
        _busy = true;
        _error = null;
      }),
    );
    if (!mounted || !sent) return;
    if (refusal == null) {
      widget.resume();
    } else {
      setState(() {
        _busy = false;
        _error = refusal;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final options = usageWaitOptions(context, widget.rivet.id);
    final alternative = options?.alternative;
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.m),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            rivetPausedLine(widget.rivet.name, widget.wait),
            style: type.body.copyWith(color: palette.textMuted),
          ),
          if (alternative != null) ...[
            const SizedBox(height: Space.s),
            Button(
              label: 'Continue on ${alternative.providerName}',
              onPressed: _busy ? null : () => _continue(options!),
            ),
          ],
          if (_error case final error?) ...[
            const SizedBox(height: Space.xs),
            Text(error, style: type.caption.copyWith(color: palette.danger)),
          ],
        ],
      ),
    );
  }
}

/// Why Rivet can't set it up now, from its [wait]: "Rivet is paused until
/// your Claude limit resets. Set it up here instead."
String rivetPausedLine(String name, String wait) {
  final limit = RegExp(
    r'^Waiting for your (.+?) (?:usage|spending limit) to reset',
  ).firstMatch(wait);
  final why = limit != null
      ? 'is paused until your ${limit.group(1)} limit resets'
      : 'is paused: ${wait.isEmpty ? wait : wait[0].toLowerCase() + wait.substring(1)}';
  return '$name $why. Set it up here instead.';
}

/// The Projects heading's "+": New project… (asking Rivet, or its form),
/// New group…, then Collapse all and Expand all, which fold or open every
/// group and project. With a pointer, a menu under it; by touch, the
/// actions sheet.
class _ProjectsAdd extends StatelessWidget {
  const _ProjectsAdd();

  static const _newProject = _AskRivet(
    tip: 'New project',
    starter: 'Set up a new project for ',
    fallback: _projectForm,
  );

  static Widget _projectForm(BuildContext context, VoidCallback close) =>
      CreateProjectForm(close: close);

  Future<void> _open(BuildContext context) async {
    final box = context.findRenderObject();
    final items = <PointerMenuItem<String>?>[
      PointerMenuItem(
        'New project…',
        'project',
        glyph: (color) => FolderGlyph(color: color),
      ),
      PointerMenuItem(
        'New group…',
        'group',
        glyph: (color) => ProjectGroupGlyph(color: color),
      ),
      null,
      const PointerMenuItem('Collapse all', 'collapse'),
      const PointerMenuItem('Expand all', 'expand'),
    ];
    final chosen = !touchFirst(context) && box is RenderBox && box.hasSize
        ? await showPointerMenu<String>(
            context,
            at: box.localToGlobal(Offset(0, box.size.height)),
            items: items,
            label: 'Projects',
          )
        : await showActions<String>(
            context,
            title: 'Projects',
            actions: sheetActionsOf(items),
            beside: true,
          );
    if (chosen == null || !context.mounted) return;
    final backend = AppScope.of(context);
    switch (chosen) {
      case 'project':
        _newProject._ask(context);
      case 'group':
        await newProjectGroup(context);
      case 'collapse':
        foldAllProjects(backend, collapsed: true);
      case 'expand':
        foldAllProjects(backend, collapsed: false);
    }
  }

  @override
  Widget build(BuildContext context) => Builder(
    builder: (context) =>
        _QuietPlus(tip: 'New project or group', onTap: () => _open(context)),
  );
}

/// A quiet "+" that sets something up: by asking Rivet, or by its form
/// ([askRivetOrForm]). [tip] says what it adds ("New project"), not who.
class _AskRivet extends StatelessWidget {
  const _AskRivet({
    required this.starter,
    required this.fallback,
    required this.tip,
    this.agentIn,
  });

  final String starter;
  final Widget Function(BuildContext context, VoidCallback close) fallback;
  final String tip;

  /// A new agent's "+": where it runs is asked first ([newAgentIn]).
  final Project? agentIn;

  void _ask(BuildContext context, {Offset? at}) => switch (agentIn) {
    final project? => unawaited(newAgentIn(context, project, at: at)),
    null => askRivetOrForm(context, starter, fallback),
  };

  @override
  Widget build(BuildContext context) => _QuietPlus(
    tip: tip,
    onTap: () {
      final box = context.findRenderObject();
      _ask(
        context,
        at: touchFirst(context) || box is! RenderBox
            ? null
            : box.localToGlobal(box.size.bottomLeft(Offset.zero)),
      );
    },
  );
}

/// A new agent in [project]. Once this Claktory has another computer, where
/// it runs is asked first: a menu at [at] (global), or the actions sheet by
/// touch. Here, Rivet sets it up as always; on another computer, New
/// agent's form opens with that computer chosen, since only the person
/// places an agent there.
Future<void> newAgentIn(
  BuildContext context,
  Project project, {
  Offset? at,
}) async {
  final workspace = AppScope.of(context).workspace.workspace;
  final starter = 'Add an agent to ${project.name} that ';
  Widget form(BuildContext context, VoidCallback close, [String on = '']) =>
      CreateAgentForm(projectId: project.id, computerId: on, close: close);
  final computers = [
    for (final computer in workspace.computers)
      if (computer.state != ComputerState.COMPUTER_STATE_REMOVING) computer,
  ];
  if (computers.isEmpty) {
    askRivetOrForm(context, starter, form);
    return;
  }
  final items = <PointerMenuItem<String>?>[
    PointerMenuItem(
      'On ${homeComputer(workspace)}',
      '',
      glyph: (color) => ExtensionGlyph(icon: 'house', name: '', color: color),
    ),
    null,
    for (final computer in computers)
      PointerMenuItem(
        computerConnected(computer)
            ? 'On ${computerName(computer)}'
            : 'On ${computerName(computer)} · ${computerStateText(computer)}',
        computer.id,
        glyph: (color) =>
            ExtensionGlyph(icon: 'server', name: '', color: color),
      ),
  ];
  final title = 'New agent in ${project.name}';
  // The + that asked shows only while the pointer is over its row, so it's
  // gone once the menu takes the pointer: carry on from the sidebar.
  BuildContext window = context;
  context.visitAncestorElements((element) {
    if (element.widget is! Sidebar) return true;
    window = element;
    return false;
  });
  final chosen = at != null
      ? await showPointerMenu<String>(
          context,
          at: at,
          items: items,
          label: title,
        )
      : await showActions<String>(
          context,
          title: title,
          actions: sheetActionsOf(items),
          beside: true,
        );
  final from = context.mounted ? context : window;
  if (chosen == null || !from.mounted) return;
  if (chosen.isEmpty) {
    askRivetOrForm(from, starter, form);
  } else {
    unawaited(
      showModal(from, (context, close) => form(context, close, chosen)),
    );
  }
}

/// A caption's quiet "+" on a Mac: a 20px square, its [tip] on hover. On a
/// phone, a [HeaderButton] at the row's end instead.
class _QuietPlus extends StatelessWidget {
  const _QuietPlus({required this.tip, required this.onTap, this.glyph});

  final String tip;
  final VoidCallback onTap;

  /// In place of the +: a project's ⋯, say.
  final Widget Function(Color color)? glyph;

  Widget _glyph(Color color) =>
      glyph?.call(color) ??
      ExtensionGlyph(icon: 'plus', name: '+', color: color);

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    if (isPhoneLayout(context)) {
      return HeaderButton(label: tip, inRow: true, onTap: onTap, glyph: _glyph);
    }
    return _FingerTarget(
      // At its row's end: nothing after it that takes a tap.
      after: 0,
      child: HoverCard(
        card: (context) => Text(tip),
        child: Semantics(
          button: true,
          label: tip,
          child: Pressable(
            onTap: onTap,
            builder: (context, hovered) => AnimatedContainer(
              duration: Motion.fast,
              curve: Curves.easeOut,
              width: 20 * _growth(context, 16),
              height: 20 * _growth(context, 16),
              alignment: Alignment.center,
              decoration: BoxDecoration(
                color: hovered ? palette.hover : const Color(0x00000000),
                borderRadius: BorderRadius.circular(Radii.control),
              ),
              child: Transform.scale(
                scale: 0.875,
                child: _grown(
                  context,
                  _glyph(hovered ? palette.textMuted : palette.textFaint),
                  size: 16,
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Where agents live: a project, or the workspace (empty [projectId]), whose
/// agents (Rivet) stand at the top of the sidebar with no heading. New
/// agents go in projects, through the project row's "+" ([_AskRivet]). Its
/// agents show as one tree, the team, in the order the backend sends them,
/// each under its lead, whatever folder they work in: a folder shows on an
/// agent's row ([_folderTag]), never as a heading. Dropping an agent on the place itself (its
/// header, or below its agents) puts it at the place's top level; rows
/// take drops before, after and onto themselves.
class _Place extends StatelessWidget {
  const _Place({
    required this.projectId,
    required this.header,
    required this.agents,
    required this.selectedAgentId,
    this.folders = const [],
    this.projectName = '',
    this.indent = 0,
    this.collapsed = false,
  });

  /// Folded by its row: only the row shows.
  final bool collapsed;

  final String projectId;

  /// The project's folders, for the folder its agents' rows name.
  final List<ProjectFolder> folders;

  /// The project's name: the folder an agent in the project's own folder
  /// works in, named on its row under a lead in another.
  final String projectName;

  /// The project's row; null for the workspace, which has no heading.
  final Widget? header;
  final List<Agent> agents;
  final String selectedAgentId;

  /// How far this place's agents sit in from its header.
  final double indent;

  /// The request that puts [agent] at this place's top level, last, from
  /// under its lead. Where it works stays as it is: a drag never changes an
  /// agent's folder.
  ArrangeAgent _toPlace(Agent agent) {
    final arrange = ArrangeAgent(agentId: agent.id);
    if (agent.projectId != projectId) arrange.projectId = projectId;
    return arrange;
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    // A pipe's liaison has no row: its pipe's row speaks for it.
    final agents = [
      for (final agent in this.agents)
        if (agent.pipeId.isEmpty) agent,
    ];
    // The folders it has: an agent in one it no longer has works in the
    // project's own.
    final folderNames = {for (final folder in folders) folder.id: folder.name};
    String folderOf(Agent agent) =>
        folderNames.containsKey(agent.folderId) ? agent.folderId : '';
    final workspace = backend.workspace.workspace;
    // Its pipes to other Claktories: each group with its pipes, then the
    // pipes in none.
    final pipeRows = projectId.isEmpty
        ? (groups: const <(PipeGroup, List<Pipe>)>[], loose: const <Pipe>[])
        : pipeRowsIn(workspace, projectId);
    final selectedPipeId = AppScope.scope(context).page.value == AppPage.agent
        ? workspace.selectedPipeId
        : '';
    // The agents on Claktory's own computer, then a box for each other
    // computer with agents here, in Settings → Computers' order.
    final roots = _tree([
      for (final agent in agents)
        if (computerOf(workspace, agent) == null) agent,
    ]);
    final boxes = [
      for (final computer in workspace.computers)
        if (agents.any((agent) => agent.computerId == computer.id))
          (
            computer,
            _tree([
              for (final agent in agents)
                if (agent.computerId == computer.id) agent,
            ]),
          ),
    ];
    // Rows keep room for a disclosure once any agent here has others under
    // it, so the dots stay in a column.
    final gutter = agents.any(
      (agent) => agents.any((other) => other.parentId == agent.id),
    );

    void select(Agent agent, {bool reach = false}) =>
        _selectAgent(context, agent, reach: reach);
    final pinIds = [for (final agent in pinnedAgents(workspace)) agent.id];

    // Reports sit in under their lead, up to a few levels: deeper ones
    // line up with the last, so names keep their room.
    final cap = touchFirst(context) ? 3 : 4;
    // On a phone each level is a small step, its disclosure at the row's
    // end as iOS's outlines have it, so depth doesn't eat the left edge.
    final phone = isPhoneLayout(context);
    Widget branch(
      _Node node,
      List<_Node> siblings, [
      int depth = 0,
      Agent? lead,
    ]) {
      final children = node.children;
      final open = children.isNotEmpty && !node.agent.collapsed;
      final inset = depth < cap ? (phone ? Space.m : Space.l) : 0.0;
      final agent = node.agent;
      // Its folder, named only where it differs from its lead's (at the top
      // level, from the project's own): a fact about the agent.
      final folder = projectId.isEmpty
          ? ''
          : _folderTag(
              folderOf(agent),
              lead == null ? '' : folderOf(lead),
              folderNames,
              projectName,
            );
      final siblingIds = [for (final sibling in siblings) sibling.agent.id];
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // The same row while nothing it shows changed: another agent's
          // step builds only that agent's row.
          Kept(
            inputs: [
              agent,
              // Folded, it speaks for the agents under it; open, it needs
              // only which they are.
              agent.collapsed
                  ? _all(children)
                  : [for (final child in children) child.agent.id],
              backend.workspace.agent(agent.leadId),
              workspace.selectedAgentId,
              projectId,
              folder,
              selectedAgentId,
              gutter && !phone,
              inset,
              siblingIds,
              // Pin or Unpin, and what a folded row leaves out.
              pinIds,
            ],
            builder: (_) => _AgentRow(
              agent: agent,
              projectId: projectId,
              folder: folder,
              selected: agent.id == selectedAgentId,
              onTap: () => select(agent),
              onReach: () => select(agent, reach: true),
              gutter: gutter && !phone,
              children: children,
              siblings: siblingIds,
              inset: inset,
            ),
          ),
          if (children.isNotEmpty)
            AnimatedSize(
              duration: Motion.base,
              curve: Curves.easeOut,
              alignment: Alignment.topCenter,
              child: open
                  ? Padding(
                      padding: EdgeInsets.only(left: inset),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          for (final child in children)
                            branch(child, children, depth + 1, agent),
                        ],
                      ),
                    )
                  : const SizedBox(width: double.infinity),
            ),
        ],
      );
    }

    // In the top group, a project's agent dropped in a gap is pinned first
    // under it rather than moved out of its project: only Rivet's row
    // itself takes it out.
    bool pins(Agent agent) =>
        projectId.isEmpty && pinLabel(workspace, agent) != null;
    return DragTarget<String>(
      // Takes what the rows don't: to this place's top level, last.
      onWillAcceptWithDetails: (details) {
        final agent = backend.workspace.agent(details.data);
        return agent != null &&
            (pins(agent) ||
                agent.projectId != projectId ||
                agent.parentId.isNotEmpty);
      },
      onMove: (details) {
        final agent = backend.workspace.agent(details.data);
        if (agent == null) return;
        _dropSays.value = pins(agent)
            ? _sayPin(backend.workspace.workspace, agent)
            : _sayDrop(backend.workspace.workspace, agent, _toPlace(agent));
      },
      onLeave: (_) => _dropSays.value = null,
      onAcceptWithDetails: (details) {
        _dropSays.value = null;
        final agent = backend.workspace.agent(details.data);
        if (agent == null) return;
        if (pins(agent)) {
          unawaited(
            pinAgentBefore(context, agent, _firstPin(workspace, agent)),
          );
        } else {
          _arrangeOrSay(context, agent, _toPlace(agent));
        }
      },
      builder: (context, candidates, _) => AnimatedContainer(
        duration: Motion.fast,
        curve: Curves.easeOut,
        decoration: BoxDecoration(
          color: candidates.isEmpty ? null : palette.hover,
          borderRadius: BorderRadius.circular(Radii.panel),
          border: Border.all(
            color: candidates.isEmpty
                ? const Color(0x00000000)
                : palette.signal,
          ),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ?header,
            AnimatedSize(
              duration: Motion.base,
              curve: Curves.easeOut,
              alignment: Alignment.topCenter,
              child: collapsed
                  ? const SizedBox(width: double.infinity)
                  : Padding(
                      padding: EdgeInsets.only(left: indent),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          // Its pipes to other Claktories first, within reach
                          // however many agents follow: its groups,
                          // each with its pipes, then the pipes in none.
                          // Keyed, so a row stays itself when one above it goes
                          // (a menu open on it keeps its place).
                          for (final (group, inIt) in pipeRows.groups)
                            _PipeGroupRow(
                              key: ValueKey('pipe-group-slot/${group.id}'),
                              group: group,
                              pipes: inIt,
                              selectedPipeId: selectedPipeId,
                            ),
                          for (final pipe in pipeRows.loose)
                            _PipeRow(
                              key: ValueKey('pipe-slot/${pipe.id}'),
                              pipe: pipe,
                              selected: pipe.id == selectedPipeId,
                              onTap: () => _selectPipe(context, pipe),
                            ),
                          for (final root in roots) branch(root, roots),
                          for (final (computer, inIt) in boxes)
                            _ComputerBox(
                              key: ValueKey('computer-box/${computer.id}'),
                              computer: computer,
                              children: [
                                for (final root in inIt) branch(root, inIt),
                              ],
                            ),
                        ],
                      ),
                    ),
            ),
          ],
        ),
      ),
    );
  }
}

/// The agents of a place that work on another computer, in a box under
/// that computer's name and whether it's connected; a click on its head
/// opens Settings → Computers.
class _ComputerBox extends StatelessWidget {
  const _ComputerBox({
    super.key,
    required this.computer,
    required this.children,
  });

  final Computer computer;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final phone = touchFirst(context);
    final says = computerBoxSays(computer);
    final state = computerBoxState(computer);
    final name = computerName(computer);
    return Container(
      margin: const EdgeInsets.symmetric(vertical: Space.xs),
      padding: const EdgeInsets.only(bottom: Space.xs),
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(Radii.panel),
        border: Border.all(color: palette.hairline),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Semantics(
            button: true,
            label: '$name, another computer, $state',
            child: _Row(
              key: ValueKey('computer/${computer.id}'),
              onTap: () => AppScope.openSettingsAt(context, 'computers'),
              builder: (context, hovered) {
                Text nameText({required bool wraps}) => Text(
                  name,
                  maxLines: wraps ? null : 1,
                  overflow: wraps ? null : TextOverflow.ellipsis,
                  style: type.body.copyWith(
                    color: hovered ? palette.text : palette.textMuted,
                    fontWeight: FontWeight.w500,
                  ),
                );
                final stateText = Text(
                  state,
                  style: type.caption.copyWith(
                    color: switch (says) {
                      ComputerBox.connected => palette.textFaint,
                      ComputerBox.offline => palette.danger,
                      _ => palette.textMuted,
                    },
                  ),
                );
                return Row(
                  children: [
                    Padding(
                      padding: const EdgeInsets.only(right: Space.s - 2),
                      child: SizedBox(
                        width: phone ? _phoneAvatar(context) : 24,
                        child: Center(
                          child: ExtensionGlyph(
                            icon: 'server',
                            name: '',
                            color: hovered ? palette.text : palette.textMuted,
                          ),
                        ),
                      ),
                    ),
                    Expanded(
                      child: ExcludeSemantics(
                        // At the largest text sizes the name wraps, with its
                        // state under it: beside it, the state left the name
                        // no room at all.
                        child: largeText(context)
                            ? Column(
                                mainAxisSize: MainAxisSize.min,
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [nameText(wraps: true), stateText],
                              )
                            : Row(
                                children: [
                                  Expanded(child: nameText(wraps: false)),
                                  const SizedBox(width: Space.s),
                                  stateText,
                                ],
                              ),
                      ),
                    ),
                  ],
                );
              },
            ),
          ),
          ...children,
        ],
      ),
    );
  }
}

/// The folder an agent's row names: [folder] ("" for the project's
/// own) when it isn't its [lead]'s, or at the top level the project's own;
/// "" when it's the same. The project's own goes by [projectName].
String _folderTag(
  String folder,
  String lead,
  Map<String, String> names,
  String projectName,
) {
  if (folder == lead) return '';
  return folder.isEmpty ? projectName : names[folder] ?? '';
}

/// An agent and the agents nested under it.
class _Node {
  _Node(this.agent);

  final Agent agent;
  final children = <_Node>[];
}

/// [agents] as a tree, each under its parent and in their order. An agent
/// whose parent isn't among them is at the top level, and so is one caught
/// in a loop, so every agent shows.
List<_Node> _tree(List<Agent> agents) {
  final nodes = {for (final agent in agents) agent.id: _Node(agent)};
  final parentOf = <String, _Node>{};
  for (final agent in agents) {
    final parent = nodes[agent.parentId];
    if (parent != null && agent.parentId != agent.id) {
      parentOf[agent.id] = parent;
    }
  }
  // Break loops: walk up from each agent; one that meets itself is cut
  // loose from its parent.
  for (final agent in agents) {
    final seen = <String>{agent.id};
    var at = parentOf[agent.id];
    while (at != null) {
      if (!seen.add(at.agent.id)) {
        parentOf.remove(agent.id);
        break;
      }
      at = parentOf[at.agent.id];
    }
  }
  final roots = <_Node>[];
  for (final agent in agents) {
    final node = nodes[agent.id]!;
    final parent = parentOf[agent.id];
    if (parent == null) {
      roots.add(node);
    } else {
      parent.children.add(node);
    }
  }
  return roots;
}

/// The ids of every agent nested under [agentId], however deep.
Set<String> _descendants(List<Agent> agents, String agentId) {
  final found = <String>{};
  var frontier = {agentId};
  while (frontier.isNotEmpty) {
    final next = <String>{};
    for (final agent in agents) {
      if (frontier.contains(agent.parentId) && found.add(agent.id)) {
        next.add(agent.id);
      }
    }
    frontier = next;
  }
  return found;
}

/// A focusable sidebar row: hover tint, signal focus ring, Enter activates.
class _Row extends StatefulWidget {
  const _Row({
    super.key,
    required this.onTap,
    required this.builder,
    this.selected = false,
    this.onSecondaryTap,
    this.onMenuKey,
    this.underlay,
    this.height = 28,
    this.holdForMenu = true,
    this.onDoubleClick,
  });

  final VoidCallback onTap;

  /// A pointer's second click in quick succession, in place of a second
  /// [onTap]: the first click's [onTap] has run already, at once.
  final VoidCallback? onDoubleClick;

  /// A finger's touch and hold is [onSecondaryTap], unless the row drags
  /// on a hold instead (a project's).
  final bool holdForMenu;

  /// Agents' rows are taller, for their characters.
  final double height;

  /// Behind its content, across the whole row, such as a [WorkingWave].
  final Widget? underlay;

  /// A right click.
  final VoidCallback? onSecondaryTap;

  /// The menu from the keyboard, the row focused: Shift-F10 or the menu
  /// key, where VoiceOver on a Mac reaches it; else
  /// [onSecondaryTap].
  final VoidCallback? onMenuKey;
  final bool selected;
  final Widget Function(BuildContext context, bool hovered) builder;

  @override
  State<_Row> createState() => _RowState();
}

/// Opens a row's menu from the keyboard.
class _MenuIntent extends Intent {
  const _MenuIntent();
}

class _RowState extends State<_Row> {
  var _hovered = false;
  var _focused = false;
  final _focus = FocusNode(debugLabel: 'sidebar row');

  /// The pointer's last press and when it came, and the click before it,
  /// if it was one: when it was let go, and where.
  TapDownDetails? _down;
  DateTime? _downAt;
  ({DateTime at, Offset where})? _clicked;

  /// A double click is timed from the first click's release to the second
  /// press, as the platforms time theirs: a second click held a moment
  /// before it's let go is still one.
  void _tapped() {
    final down = _down;
    final downAt = _downAt;
    final before = _clicked;
    final pointer =
        down != null &&
        down.kind != PointerDeviceKind.touch &&
        down.kind != PointerDeviceKind.stylus;
    final now = clock.now();
    if (widget.onDoubleClick case final double?
        when pointer &&
            before != null &&
            downAt != null &&
            downAt.difference(before.at) <= kDoubleTapTimeout &&
            (down.globalPosition - before.where).distance <= kDoubleTapSlop) {
      _clicked = null;
      double();
      return;
    }
    _clicked = pointer ? (at: now, where: down.globalPosition) : null;
    widget.onTap();
  }

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final phone = touchFirst(context);
    // A name over two lines grows a pointer's row too.
    final large = largeText(context);
    return FocusableActionDetector(
      focusNode: _focus,
      mouseCursor: SystemMouseCursors.click,
      // Not while an agent is dragged over it: only where it can land
      // says so.
      onShowHoverHighlight: (value) =>
          setState(() => _hovered = value && !sidebarDragging.value),
      onShowFocusHighlight: (value) => setState(() => _focused = value),
      shortcuts: {
        if ((widget.onMenuKey ?? widget.onSecondaryTap) != null) ...{
          const SingleActivator(LogicalKeyboardKey.f10, shift: true):
              const _MenuIntent(),
          const SingleActivator(LogicalKeyboardKey.contextMenu):
              const _MenuIntent(),
        },
      },
      actions: {
        ActivateIntent: CallbackAction<ActivateIntent>(
          onInvoke: (_) {
            widget.onTap();
            return null;
          },
        ),
        _MenuIntent: CallbackAction<_MenuIntent>(
          onInvoke: (_) {
            (widget.onMenuKey ?? widget.onSecondaryTap)?.call();
            return null;
          },
        ),
      },
      // VoiceOver on a Mac moving the keyboard's focus to its cursor
      // (VO-Command-F4, or keyboard focus following it) tells the app only
      // that the row gained VoiceOver's focus: the row takes the
      // keyboard's then, so Shift-F10 opens its menu. A screen reader hears
      // a button, and the row that's open as selected.
      child: Semantics(
        button: true,
        selected: widget.selected ? true : null,
        onDidGainAccessibilityFocus:
            defaultTargetPlatform == TargetPlatform.macOS
            ? _focus.requestFocus
            : null,
        // When the press came, not when the tap is known (up to
        // kPressTimeout later).
        child: Listener(
          onPointerDown: (_) => _downAt = clock.now(),
          child: GestureDetector(
            onTapDown: (details) => _down = details,
            onTap: _tapped,
            onSecondaryTap: widget.onSecondaryTap,
            // A phone's right click.
            onLongPress: widget.holdForMenu ? widget.onSecondaryTap : null,
            child: AnimatedContainer(
              duration: Motion.fast,
              curve: Curves.easeOut,
              // On a phone, a finger's size at least, growing with the text.
              height: phone || large ? null : widget.height,
              constraints: phone
                  ? BoxConstraints(
                      minHeight: PhonePlatformPolicy.least(
                        context,
                        DenseList.of(context)
                            ? (widget.height > 28
                                  ? Touch.denseRow
                                  : Touch.denseLine)
                            : (widget.height > 28 ? Touch.row : Touch.target),
                      ),
                    )
                  : large
                  ? BoxConstraints(minHeight: widget.height)
                  : null,
              padding: const EdgeInsets.symmetric(horizontal: Space.s),
              decoration: BoxDecoration(
                color: widget.selected
                    ? palette.selected
                    : _hovered
                    ? palette.hover
                    : const Color(0x00000000),
                borderRadius: BorderRadius.circular(Radii.control),
                border: Border.all(
                  color: _focused ? palette.signal : const Color(0x00000000),
                ),
              ),
              child: widget.underlay == null
                  ? widget.builder(context, _hovered)
                  : Stack(
                      clipBehavior: Clip.none,
                      // A phone's row grows: its content stays in the middle.
                      alignment: phone
                          ? AlignmentDirectional.centerStart
                          : AlignmentDirectional.topStart,
                      children: [
                        // Out to the row's edges, through its padding.
                        Positioned(
                          left: -Space.s,
                          right: -Space.s,
                          top: 0,
                          bottom: 0,
                          child: widget.underlay!,
                        ),
                        widget.builder(context, _hovered),
                      ],
                    ),
            ),
          ),
        ),
      ),
    );
  }
}

/// [project]'s menu, one list on every device:
/// Files, Add an agent…, Connect a pipe…, New pipe group… (once it has
/// a pipe), then Show only this project (Show all projects while it's the
/// one shown; not on a phone) and Project settings…. With a pointer, a menu at [at] (global);
/// by touch, the actions sheet (a popover by the row on an iPad). Its ⋯, a
/// right click, Shift-F10 and the menu key all open it.
Future<void> projectMenu(
  BuildContext context,
  Project project, {
  Offset? at,
}) async {
  final backend = AppScope.of(context);
  final workspace = backend.workspace.workspace;
  final focused = workspace.focusedProjectId == project.id;
  final focuses = !phoneShowsAllProjects(context);
  final hasPipes = workspace.pipes.any((pipe) => pipe.projectId == project.id);
  // In a drawer, the phone's Files page; on an iPad's wide layouts, a pane
  // beside the conversation.
  final files = PhoneProjects.of(context)?.files;
  final items = <PointerMenuItem<String>?>[
    PointerMenuItem(
      'Files',
      'files',
      glyph: (color) => FolderGlyph(color: color),
    ),
    PointerMenuItem(
      'Add an agent…',
      'agent',
      glyph: (color) => ExtensionGlyph(icon: 'plus', name: '', color: color),
    ),
    PointerMenuItem(
      'Connect a pipe…',
      'pipe',
      glyph: (color) => PortalGlyph(color: color),
    ),
    if (hasPipes)
      PointerMenuItem(
        'New pipe group…',
        'group',
        glyph: (color) =>
            ExtensionGlyph(icon: 'layers', name: '', color: color),
      ),
    null,
    ...projectGroupItems(workspace, project),
    null,
    if (focuses)
      PointerMenuItem(
        focused ? 'Show all projects' : 'Show only this project',
        'focus',
      ),
    PointerMenuItem(
      'Project settings…',
      'settings',
      glyph: (color) => CogGlyph(color: color),
    ),
  ];
  final chosen = at != null
      ? await showPointerMenu<String>(
          context,
          at: at,
          items: items,
          label: project.name,
        )
      : await showActions<String>(
          context,
          title: project.name,
          actions: sheetActionsOf(items),
          // On an iPad's wide window, a popover by the row.
          beside: true,
        );
  if (chosen == null || !context.mounted) return;
  switch (chosen) {
    case 'files':
      openFiles(context, project, phone: files);
    case 'agent':
      await newAgentIn(context, project, at: at);
    case 'pipe':
      await showModal(
        context,
        (context, close) => ConnectPipeForm(project: project, close: close),
      );
    case 'group':
      await newPipeGroup(context, projectId: project.id);
    case 'focus':
      AppScope.scope(context).history.clear();
      fireAndLog(backend.focusProject(focused ? '' : project.id));
    case 'settings':
      _openProjectSettings(context, project);
    default:
      await projectGroupChosen(context, project, chosen, at: at);
  }
}

void _openProjectSettings(BuildContext context, Project project) => showModal(
  context,
  (context, close) => ProjectSettingsForm(project: project, close: close),
);

/// Closes [project]'s Files pane beside the selected agent, if it shows.
void _closeFiles(BuildContext context, Project project) {
  final backend = AppScope.of(context);
  final agent = backend.workspace.selectedAgent;
  if (agent == null) return;
  final root = layoutOf(agent);
  final pane = filesPane(root, project.id);
  if (pane == null) return;
  if (layout.close(root, pane.id) case final next?) {
    fireAndLog(backend.setLayout(agent.id, next));
  }
}

/// A project's ⋯ in its row's end: a 44-point button by touch (always
/// there), a 20px one on a Mac's hover. Opens [projectMenu] under itself.
class _ProjectMore extends StatelessWidget {
  const _ProjectMore({required this.project, this.onOpen, this.onClosed});

  final Project project;

  /// The menu opened, and closed: a Mac's ⋯ stays while it's open.
  final VoidCallback? onOpen;
  final VoidCallback? onClosed;

  Future<void> _open(BuildContext context) async {
    final box = context.findRenderObject();
    final touch = touchFirst(context);
    onOpen?.call();
    try {
      await projectMenu(
        context,
        project,
        at: touch || box is! RenderBox || !box.hasSize
            ? null
            : box.localToGlobal(Offset(0, box.size.height)),
      );
    } finally {
      onClosed?.call();
    }
  }

  @override
  Widget build(BuildContext context) {
    final label = '${project.name} options';
    if (touchFirst(context)) {
      return HeaderButton(
        inRow: true,
        label: label,
        onTap: () => unawaited(_open(context)),
        glyph: (color) => glyphWithText(
          context,
          ExtensionGlyph(
            icon: 'ellipsis',
            name: 'More',
            color: color,
            size: 20,
          ),
          size: 20,
        ),
      );
    }
    return _QuietPlus(
      tip: label,
      glyph: (color) => MoreGlyph(color: color),
      onTap: () => unawaited(_open(context)),
    );
  }
}

/// The button on a project's row while its Files pane is open beside the
/// conversation, tinted: a click closes it (Files itself is in ⋯). On
/// the focused project's heading by touch it stays, always, and opens it.
class _FilesButton extends StatelessWidget {
  const _FilesButton({required this.project, required this.shown});

  final Project project;
  final bool shown;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final tip = shown ? 'Hide files' : 'Show files';
    return _FingerTarget(
      // The gap after it, when it ends the row.
      after: Space.xs,
      child: HoverCard(
        card: (context) => Text(tip),
        child: Semantics(
          button: true,
          label: tip,
          child: Pressable(
            onTap: () => shown
                ? _closeFiles(context, project)
                : openFiles(
                    context,
                    project,
                    phone: PhoneProjects.of(context)?.files,
                  ),
            builder: (context, hovered) => AnimatedContainer(
              duration: Motion.fast,
              curve: Curves.easeOut,
              width: 20,
              height: 20,
              alignment: Alignment.center,
              decoration: BoxDecoration(
                color: hovered ? palette.hover : const Color(0x00000000),
                borderRadius: BorderRadius.circular(Radii.control),
              ),
              child: Transform.scale(
                scale: 0.875,
                child: FileGlyph(
                  color: shown || hovered
                      ? palette.textMuted
                      : palette.textFaint,
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// A small button in a row (20 points square) that a finger can hit: with
/// touch, a tap within a finger's target of it ([Touch.target] wide, ending
/// [after] points past it, and as tall as its row lets it be) counts as on
/// it. It looks and lays out as before; with a pointer alone,
/// only the button itself.
class _FingerTarget extends SingleChildRenderObjectWidget {
  const _FingerTarget({required this.after, required super.child});

  /// The room after the button within the [Row] it's in: a tap past the
  /// row's own end never reaches it (the padding around the row doesn't
  /// count), so the target reaches back before it instead.
  final double after;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderFingerTarget(after: after, touch: touchFirst(context));

  @override
  void updateRenderObject(BuildContext context, RenderObject renderObject) {
    (renderObject as _RenderFingerTarget)
      ..after = after
      ..touch = touchFirst(context);
  }
}

class _RenderFingerTarget extends RenderProxyBox {
  _RenderFingerTarget({required this.after, required this.touch});

  double after;
  bool touch;

  @override
  bool hitTest(BoxHitTestResult result, {required Offset position}) {
    final child = this.child;
    if (!touch || child == null) {
      return super.hitTest(result, position: position);
    }
    final side = math.min(
      after,
      math.max(0.0, (Touch.target - size.width) / 2),
    );
    final dy = math.max(0.0, (Touch.target - size.height) / 2);
    final area = Rect.fromLTRB(
      math.min(0, size.width + side - Touch.target),
      -dy,
      size.width + side,
      size.height + dy,
    );
    if (!area.contains(position)) return false;
    // Anywhere in it is the button's middle.
    final middle = size.center(Offset.zero);
    if (!child.hitTest(result, position: middle)) return false;
    result.add(BoxHitTestEntry(this, position));
    return true;
  }
}

/// A project: a disclosure, a folder glyph and its name. A click folds its
/// pipes and agents away, or shows them; folded, it speaks for them,
/// with what waits and a wave while one works. Its ⋯ opens its menu
/// ([projectMenu]): on a Mac on hover (with the + that asks Rivet for a new
/// agent in it) and while the menu is open, always by touch. A right click
/// opens the menu where the pointer is; from the keyboard ← folds, →
/// unfolds, and Return, Shift-F10 or the menu key open it. A finger's touch
/// and hold picks it up to move ([_ProjectSlot]); let go without moving,
/// it's the menu.
class _ProjectRow extends StatefulWidget {
  const _ProjectRow({required this.project, this.hidden = const []});

  final Project project;

  /// Folded, the agents it hides (pinned ones in sight left out).
  final List<Agent> hidden;

  @override
  State<_ProjectRow> createState() => _ProjectRowState();
}

class _ProjectRowState extends State<_ProjectRow> {
  /// Where a pointer last pressed it: a right click's menu opens there.
  Offset? _downAt;
  PointerDeviceKind? _downKind;

  /// Its menu is open: a Mac's ⋯ stays in sight.
  var _menuOpen = false;

  Project get project => widget.project;

  void _fold(bool collapsed) {
    if (collapsed == project.collapsed) return;
    fireAndLog(AppScope.of(context).setProjectCollapsed(project.id, collapsed));
  }

  Future<void> _menu({Offset? at}) async {
    setState(() => _menuOpen = true);
    try {
      await projectMenu(context, project, at: at);
    } finally {
      if (mounted) setState(() => _menuOpen = false);
    }
  }

  /// From the keyboard, under the row's start, as a menu bar's would.
  void _menuFromKeys() {
    final box = context.findRenderObject();
    unawaited(
      _menu(
        at: touchFirst(context) || box is! RenderBox || !box.hasSize
            ? null
            : box.localToGlobal(Offset(Space.l, box.size.height)),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return _glowFor(context, project, _row(context, palette));
  }

  Widget _row(BuildContext context, Palette palette) {
    final phone = isPhoneLayout(context);
    final touch = touchFirst(context);
    final folded = project.collapsed;
    final hidden = folded ? widget.hidden : const <Agent>[];
    final waiting = waitingIn(hidden);
    final working = hidden.any(atWork);
    final unseen = hidden.any((agent) => agent.unseen);
    final stands = unseen || waiting > 0;
    final chevron = AnimatedRotation(
      turns: folded ? 0 : 0.25,
      duration: Motion.fast,
      curve: Curves.easeOut,
      child: _disclosure(context, palette.textFaint),
    );
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.arrowLeft): () => _fold(true),
        const SingleActivator(LogicalKeyboardKey.arrowRight): () =>
            _fold(false),
        const SingleActivator(LogicalKeyboardKey.enter): _menuFromKeys,
        const SingleActivator(LogicalKeyboardKey.numpadEnter): _menuFromKeys,
      },
      child: Listener(
        onPointerDown: (event) {
          _downAt = event.position;
          _downKind = event.kind;
        },
        child: Semantics(
          expanded: !folded,
          child: _Row(
            onTap: () {
              unawaited(HapticFeedback.selectionClick());
              _fold(!folded);
            },
            // A right click: the menu where the pointer is.
            onSecondaryTap: () => unawaited(
              _menu(
                at:
                    _downKind == PointerDeviceKind.touch ||
                        _downKind == PointerDeviceKind.stylus
                    ? null
                    : _downAt,
              ),
            ),
            onMenuKey: _menuFromKeys,
            holdForMenu: false,
            // Folded, a quiet wave while one of its agents works, as a
            // folded agent's row has.
            underlay: working
                ? WorkingWave(
                    color: palette.text,
                    peak: 0.07,
                    radius: Radii.control - 1,
                  )
                : null,
            builder: (context, hovered) {
              final color = hovered || stands
                  ? palette.text
                  : palette.textMuted;
              return _NameRow(
                name: project.name,
                style: TypeScale.of(context).body.copyWith(
                  color: color,
                  fontWeight: stands ? FontWeight.w600 : null,
                ),
                before: [
                  // The disclosure first, as folders' were; on a phone at
                  // the row's end, as its agents have it.
                  if (!phone)
                    SizedBox(
                      width: _disclosureWidth(context, small: Space.m + 2),
                      child: Align(
                        alignment: Alignment.centerLeft,
                        child: chevron,
                      ),
                    ),
                  SizedBox(
                    width: Space.l + 2 + 14 * (_growth(context, 14) - 1),
                    child: Align(
                      alignment: Alignment.centerLeft,
                      child: _grown(
                        context,
                        FolderGlyph(color: color),
                        size: 14,
                      ),
                    ),
                  ),
                ],
                badges: [
                  if (waiting > 0)
                    _needsYou(waitingLabel(project.name, waiting), waiting)
                  else if (unseen)
                    Padding(
                      padding: const EdgeInsets.only(
                        left: Space.s,
                        right: Space.xs,
                      ),
                      child: Semantics(
                        label: '${project.name} has something new',
                        child: Dot(
                          color: palette.textMuted,
                          size: _dotSize(context),
                        ),
                      ),
                    ),
                ],
                after: [
                  // Its Files open: the glyph that closes it.
                  if (filesShown(context, project.id)) ...[
                    _FilesButton(project: project, shown: true),
                    const SizedBox(width: Space.xs),
                  ],
                  if (touch)
                    _ProjectMore(project: project)
                  else ...[
                    if (hovered || _menuOpen) ...[
                      _askForAgent(project),
                      const SizedBox(width: Space.xs),
                      _ProjectMore(
                        project: project,
                        onOpen: () => setState(() => _menuOpen = true),
                        onClosed: () {
                          if (mounted) setState(() => _menuOpen = false);
                        },
                      ),
                    ],
                  ],
                  if (phone)
                    SizedBox(
                      width: Touch.target - Space.s,
                      child: Center(child: chevron),
                    ),
                ],
              );
            },
          ),
        ),
      ),
    );
  }
}

/// A project being dragged to another place in the projects list.
@immutable
class _ProjectDrag {
  const _ProjectDrag(this.projectId);

  final String projectId;
}

/// A project in the list, its row and its agents, that moves as folder
/// headings do: its row drags (a finger holds it first),
/// and another project dropped on this one's upper or lower half goes
/// before or after it, a signal line showing where. VoiceOver has Move up
/// and Move down. The order is the backend's projects list, archived
/// projects keeping their place in it.
class _ProjectSlot extends StatefulWidget {
  const _ProjectSlot({
    super.key,
    required this.project,
    required this.order,
    required this.shown,
    required this.place,
  });

  final Project project;

  /// Every project's id, in order, archived ones too.
  final List<String> order;

  /// The projects listed beside it, in order: its group's, or those in
  /// none, not archived.
  final List<String> shown;

  /// The project's place, with [header] as its row.
  final Widget Function(Widget header) place;

  @override
  State<_ProjectSlot> createState() => _ProjectSlotState();
}

class _ProjectSlotState extends State<_ProjectSlot> {
  /// Where the project being dragged over this one would go.
  _Drop? _drop;

  /// Where and with what the row was last pressed: a finger that holds and
  /// lets go without moving opens the project's menu.
  Offset? _downAt;
  PointerDeviceKind? _downKind;

  _Drop _zone(Offset global) {
    final box = context.findRenderObject()! as RenderBox;
    return box.globalToLocal(global).dy < box.size.height / 2
        ? _Drop.before
        : _Drop.after;
  }

  /// The project [dragged] goes before when dropped at [drop] on [target]
  /// ("" for last); null when that's where it is already.
  String? _beforeId(String dragged, String target, _Drop drop) {
    final order = widget.order;
    final others = [
      for (final id in order)
        if (id != dragged) id,
    ];
    final at = others.indexOf(target) + (drop == _Drop.after ? 1 : 0);
    final before = at < others.length ? others[at] : '';
    final now = order.indexOf(dragged);
    final current = now + 1 < order.length ? order[now + 1] : '';
    return before == current ? null : before;
  }

  /// Puts the project [projectId] before [beforeId] ("" for last), saying
  /// why if the backend won't.
  void _move(String projectId, String beforeId) {
    final backend = AppScope.of(context);
    final name = [
      for (final project in backend.workspace.workspace.projects)
        if (project.id == projectId) project.name,
    ].firstOrNull;
    backend
        .updateProject(UpdateProject(projectId: projectId, beforeId: beforeId))
        .catchError((Object error) {
          if (!mounted || error is! RequestFailure) return;
          unawaited(
            showModal(
              context,
              (context, close) => _Refused(
                title: "Couldn't move ${name ?? 'the project'}",
                why: error.message,
                close: close,
              ),
            ),
          );
        }, test: (error) => error is RequestFailure);
  }

  /// The project [id], if it's listed (not archived).
  Project? _listed(String id) {
    for (final project in AppScope.of(context).workspace.workspace.projects) {
      if (project.id == id && !project.archived) return project;
    }
    return null;
  }

  /// The project [dragged] dropped [drop] this one: into this one's group
  /// (or none) when it's from another, then in place beside it.
  Future<void> _moveBeside(String dragged, _Drop drop) async {
    final backend = AppScope.of(context);
    final workspace = backend.workspace.workspace;
    final moving = _listed(dragged);
    if (moving == null) return;
    final here = projectGroupOf(workspace, widget.project)?.id ?? '';
    final there = projectGroupOf(workspace, moving)?.id ?? '';
    if (here != there) {
      try {
        await backend.setProjectGroup(dragged, here);
      } on RequestFailure catch (failure) {
        if (!mounted) return;
        await showModal(
          context,
          (context, close) => _Refused(
            title: "Couldn't move ${moving.name}",
            why: failure.message,
            close: close,
          ),
        );
        return;
      }
      if (!mounted) return;
    }
    if (_beforeId(dragged, widget.project.id, drop) case final before?) {
      _move(dragged, before);
    }
  }

  /// Moving this project one place up or down among those listed, for
  /// VoiceOver (a drag otherwise); null at that end of the list.
  VoidCallback? _step(int by) {
    final id = widget.project.id;
    final shown = widget.shown;
    final at = shown.indexOf(id);
    final to = at + by;
    if (at < 0 || to < 0 || to >= shown.length) return null;
    final before = _beforeId(
      id,
      shown[to],
      by < 0 ? _Drop.before : _Drop.after,
    );
    if (before == null) return null;
    return () => _move(id, before);
  }

  /// A finger held the row and let go where it was: the project's menu,
  /// as a touch and hold was before it could move.
  void _ended(DraggableDetails details) {
    final at = _downAt;
    final touch =
        _downKind == PointerDeviceKind.touch ||
        _downKind == PointerDeviceKind.stylus;
    if (details.wasAccepted || !touch || at == null) return;
    if ((details.offset - at).distance > kTouchSlop) return;
    unawaited(projectMenu(context, widget.project));
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final project = widget.project;
    // Folded, it speaks for its agents: the pins in sight left out.
    final hidden = project.collapsed
        ? [
            for (final agent in AppScope.of(
              context,
            ).workspace.agentsIn(project.id))
              if (!(_pinsStay(context) &&
                  pinnedIds(AppScope.of(context).workspace.workspace)
                      .contains(agent.id)))
                agent,
          ]
        : const <Agent>[];
    // The same row while the project, its Files button and what it hides
    // are.
    final row = Kept(
      inputs: [project, filesShown(context, project.id), hidden],
      builder: (_) => _ProjectRow(project: project, hidden: hidden),
    );
    final header = Semantics(
      customSemanticsActions: {
        const CustomSemanticsAction(label: 'Move up'): ?_step(-1),
        const CustomSemanticsAction(label: 'Move down'): ?_step(1),
      },
      child: Listener(
        onPointerDown: (event) {
          _downAt = event.position;
          _downKind = event.kind;
        },
        child: _SidebarDraggable<_ProjectDrag>(
          data: _ProjectDrag(project.id),
          dragAnchorStrategy: pointerDragAnchorStrategy,
          onDragEnd: _ended,
          feedback: _DragFeedback(name: project.name, palette: palette),
          childWhenDragging: Opacity(opacity: 0.4, child: row),
          child: row,
        ),
      ),
    );
    return DragTarget<_ProjectDrag>(
      // Any project listed: one from another group, or from none, moves
      // into this one's as it goes beside it.
      onWillAcceptWithDetails: (details) =>
          details.data.projectId != project.id &&
          _listed(details.data.projectId) != null,
      onMove: (details) {
        final drop = _zone(details.offset);
        if (drop != _drop) setState(() => _drop = drop);
      },
      onLeave: (_) => setState(() => _drop = null),
      onAcceptWithDetails: (details) {
        final dragged = details.data.projectId;
        final drop = _drop ?? _zone(details.offset);
        setState(() => _drop = null);
        _moveBeside(dragged, drop);
      },
      builder: (context, _, _) => Stack(
        clipBehavior: Clip.none,
        children: [
          widget.place(header),
          // Between projects: a signal line where it would go.
          if (_drop != null)
            Positioned(
              left: 0,
              right: 0,
              top: _drop == _Drop.before ? -1 : null,
              bottom: _drop == _Drop.after ? -1 : null,
              child: Container(
                height: 2,
                decoration: BoxDecoration(
                  color: palette.signal,
                  borderRadius: BorderRadius.circular(1),
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// A project group being dragged to another place among the groups.
@immutable
class _GroupDrag {
  const _GroupDrag(this.groupId);

  final String groupId;
}

/// A project group: a row with a disclosure, the group's glyph and name,
/// its projects under it. A tap folds or opens it, the same on every
/// device (Option-click: every group); a right click, a touch and hold or
/// its ⋯ offers Rename group… and Delete group…. Folded, it speaks for its
/// projects' agents: how many projects, what waits, the wave while one
/// works, its name bold when something's new. A project dropped on it
/// moves in (not on a phone, whose drawer drags only to reorder), and one
/// held over it folded opens it after a moment, as Files does; another
/// group dropped on its upper or lower half goes before or after it.
class _ProjectGroupRow extends StatefulWidget {
  const _ProjectGroupRow({
    super.key,
    required this.group,
    required this.projects,
    required this.groups,
    required this.slot,
  });

  final ProjectGroup group;

  /// Its projects listed (not archived), in order.
  final List<Project> projects;

  /// Every group's id, in order.
  final List<String> groups;

  /// A project's place under it.
  final Widget Function(Project project) slot;

  @override
  State<_ProjectGroupRow> createState() => _ProjectGroupRowState();
}

class _ProjectGroupRowState extends State<_ProjectGroupRow> {
  /// How long a project held over the folded group takes to open it.
  static const openAfter = Duration(seconds: 1);

  Offset? _downAt;
  PointerDeviceKind? _downKind;
  var _menuOpen = false;

  /// Where what's dragged over it would go: into it (a project), or
  /// before or after it (a group).
  _Drop? _drop;
  Timer? _opening;

  ProjectGroup get group => widget.group;

  @override
  void dispose() {
    _opening?.cancel();
    super.dispose();
  }

  void _toggle() {
    unawaited(HapticFeedback.selectionClick());
    final backend = AppScope.of(context);
    final collapsed = !group.collapsed;
    // Option-click: every group with it, the Mac's way.
    if (HardwareKeyboard.instance.isAltPressed) {
      for (final other in backend.workspace.workspace.projectGroups) {
        if (other.collapsed != collapsed) {
          fireAndLog(backend.setProjectGroupCollapsed(other.id, collapsed));
        }
      }
      return;
    }
    fireAndLog(backend.setProjectGroupCollapsed(group.id, collapsed));
  }

  void _fold(bool collapsed) {
    if (collapsed == group.collapsed) return;
    fireAndLog(
      AppScope.of(context).setProjectGroupCollapsed(group.id, collapsed),
    );
  }

  Future<void> _menu({Offset? at}) async {
    setState(() => _menuOpen = true);
    try {
      await projectGroupMenu(context, group, at: at);
    } finally {
      if (mounted) setState(() => _menuOpen = false);
    }
  }

  Offset? get _pointer =>
      _downKind == PointerDeviceKind.touch ||
          _downKind == PointerDeviceKind.stylus
      ? null
      : _downAt;

  /// From the keyboard, under the row's start, as a menu bar's would.
  void _menuFromKeys() {
    final box = context.findRenderObject();
    unawaited(
      _menu(
        at: touchFirst(context) || box is! RenderBox || !box.hasSize
            ? null
            : box.localToGlobal(Offset(Space.l, 28)),
      ),
    );
  }

  /// A finger held the row and let go where it was: the group's menu.
  void _ended(DraggableDetails details) {
    final at = _downAt;
    final touch =
        _downKind == PointerDeviceKind.touch ||
        _downKind == PointerDeviceKind.stylus;
    if (details.wasAccepted || !touch || at == null) return;
    if ((details.offset - at).distance > kTouchSlop) return;
    unawaited(_menu());
  }

  /// The group [dragged] goes before when dropped at [drop] here ("" for
  /// last); null when that's where it is already.
  String? _beforeId(String dragged, _Drop drop) {
    final order = widget.groups;
    final others = [
      for (final id in order)
        if (id != dragged) id,
    ];
    final at = others.indexOf(group.id) + (drop == _Drop.after ? 1 : 0);
    final before = at < others.length ? others[at] : '';
    final now = order.indexOf(dragged);
    final current = now + 1 < order.length ? order[now + 1] : '';
    return before == current ? null : before;
  }

  void _moveGroup(String dragged, String before) {
    final backend = AppScope.of(context);
    final name = [
      for (final other in backend.workspace.workspace.projectGroups)
        if (other.id == dragged) other.name,
    ].firstOrNull;
    backend.moveProjectGroup(dragged, before).catchError((Object error) {
      if (!mounted || error is! RequestFailure) return;
      unawaited(
        showModal(
          context,
          (context, close) => _Refused(
            title: "Couldn't move ${name ?? 'the group'}",
            why: error.message,
            close: close,
          ),
        ),
      );
    }, test: (error) => error is RequestFailure);
  }

  /// Moving this group one place up or down among the groups, for
  /// VoiceOver (a drag otherwise); null at that end.
  VoidCallback? _step(int by) {
    final order = widget.groups;
    final at = order.indexOf(group.id);
    final to = at + by;
    if (at < 0 || to < 0 || to >= order.length) return null;
    final before = by < 0
        ? order[to]
        : (to + 1 < order.length ? order[to + 1] : '');
    return () => _moveGroup(group.id, before);
  }

  Project? _project(String id) {
    for (final project in widget.projects) {
      if (project.id == id) return project;
    }
    for (final project in AppScope.of(context).workspace.workspace.projects) {
      if (project.id == id && !project.archived) return project;
    }
    return null;
  }

  _Drop _zone(Offset global) {
    final box = context.findRenderObject()! as RenderBox;
    return box.globalToLocal(global).dy < Metrics.of(context).target / 2
        ? _Drop.before
        : _Drop.after;
  }

  void _left() {
    _opening?.cancel();
    _opening = null;
    if (_drop != null) setState(() => _drop = null);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final workspace = backend.workspace.workspace;
    final phone = isPhoneLayout(context);
    final touch = touchFirst(context);
    final folded = group.collapsed;
    // Folded, it speaks for its projects' agents: the pins in sight left
    // out.
    final pins = _pinsStay(context) ? pinnedIds(workspace) : const <String>{};
    final hidden = folded
        ? [
            for (final project in widget.projects)
              for (final agent in backend.workspace.agentsIn(project.id))
                if (!pins.contains(agent.id)) agent,
          ]
        : const <Agent>[];
    final waiting = waitingIn(hidden);
    final working = hidden.any(atWork);
    final unseen = hidden.any((agent) => agent.unseen);
    final stands = unseen || waiting > 0;
    final count = widget.projects.length;
    final chevron = AnimatedRotation(
      turns: folded ? 0 : 0.25,
      duration: Motion.fast,
      curve: Curves.easeOut,
      child: _disclosure(context, palette.textFaint),
    );
    final row = CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.arrowLeft): () => _fold(true),
        const SingleActivator(LogicalKeyboardKey.arrowRight): () =>
            _fold(false),
        const SingleActivator(LogicalKeyboardKey.enter): _menuFromKeys,
        const SingleActivator(LogicalKeyboardKey.numpadEnter): _menuFromKeys,
      },
      child: Semantics(
        button: true,
        expanded: !folded,
        label: projectGroupLabel(
          group,
          count,
          waiting: waiting,
          unseen: unseen,
        ),
        customSemanticsActions: {
          const CustomSemanticsAction(label: 'Move up'): ?_step(-1),
          const CustomSemanticsAction(label: 'Move down'): ?_step(1),
        },
        child: _Row(
          key: ValueKey('project-group-row/${group.id}'),
          // A finger's target in a phone's drawer, as tall as a project's
          // row elsewhere.
          height: DenseList.of(context) ? 40 : 28,
          onTap: _toggle,
          onSecondaryTap: () => unawaited(_menu(at: _pointer)),
          onMenuKey: _menuFromKeys,
          holdForMenu: false,
          underlay: working
              ? WorkingWave(
                  color: palette.text,
                  peak: 0.07,
                  radius: Radii.control - 1,
                )
              : null,
          builder: (context, hovered) {
            final color = hovered || stands ? palette.text : palette.textMuted;
            // Said by the row's own label; its ⋯ an element of its own.
            Widget quiet(Widget child) => ExcludeSemantics(child: child);
            return _NameRow(
              name: group.name,
              quiet: true,
              style: TypeScale.of(context).body.copyWith(
                color: color,
                fontWeight: stands ? FontWeight.w600 : null,
              ),
              before: [
                if (!phone)
                  quiet(
                    SizedBox(
                      width: _disclosureWidth(context, small: Space.m + 2),
                      child: Align(
                        alignment: Alignment.centerLeft,
                        child: chevron,
                      ),
                    ),
                  ),
                SizedBox(
                  width: Space.l + 2 + 14 * (_growth(context, 14) - 1),
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: _grown(
                      context,
                      ProjectGroupGlyph(color: color),
                      size: 14,
                    ),
                  ),
                ),
              ],
              badges: [
                if (folded)
                  quiet(
                    Padding(
                      padding: const EdgeInsets.only(left: Space.s),
                      child: Text(
                        '$count',
                        style: TypeScale.of(context).caption.copyWith(
                          color: hovered
                              ? palette.textMuted
                              : palette.textFaint,
                        ),
                      ),
                    ),
                  ),
                if (waiting > 0)
                  quiet(_needsYou(waitingLabel(group.name, waiting), waiting))
                else if (unseen)
                  quiet(
                    Padding(
                      padding: const EdgeInsets.only(
                        left: Space.s,
                        right: Space.xs,
                      ),
                      child: Dot(
                        color: palette.textMuted,
                        size: _dotSize(context),
                      ),
                    ),
                  ),
              ],
              after: [
                if (touch)
                  _GroupMore(group: group, onMenu: _menu)
                else if (hovered || _menuOpen) ...[
                  const SizedBox(width: Space.xs),
                  _GroupMore(group: group, onMenu: _menu),
                ],
                if (phone)
                  quiet(
                    SizedBox(
                      width: Touch.target - Space.s,
                      child: Center(child: chevron),
                    ),
                  ),
              ],
            );
          },
        ),
      ),
    );
    final header = Listener(
      onPointerDown: (event) {
        _downAt = event.position;
        _downKind = event.kind;
      },
      child: _SidebarDraggable<_GroupDrag>(
        data: _GroupDrag(group.id),
        dragAnchorStrategy: pointerDragAnchorStrategy,
        onDragEnd: _ended,
        feedback: _DragFeedback(name: group.name, palette: palette),
        childWhenDragging: Opacity(opacity: 0.4, child: row),
        child: row,
      ),
    );
    final target = DragTarget<Object>(
      onWillAcceptWithDetails: (details) => switch (details.data) {
        // A project moves in: not in a phone's drawer.
        _ProjectDrag(:final projectId) =>
          !phone &&
              _project(projectId) != null &&
              !widget.projects.any((project) => project.id == projectId),
        _GroupDrag(:final groupId) => groupId != group.id,
        _ => false,
      },
      onMove: (details) {
        final data = details.data;
        if (data is _ProjectDrag) {
          if (_drop != _Drop.onto) setState(() => _drop = _Drop.onto);
          if (group.collapsed && _opening == null) {
            _opening = Timer(openAfter, () {
              _opening = null;
              if (mounted && group.collapsed) _fold(false);
            });
          }
        } else if (data is _GroupDrag) {
          final drop = _zone(details.offset);
          if (drop != _drop) setState(() => _drop = drop);
        }
      },
      onLeave: (_) => _left(),
      onAcceptWithDetails: (details) {
        final data = details.data;
        final drop = _drop ?? _zone(details.offset);
        _left();
        if (data is _ProjectDrag) {
          if (_project(data.projectId) case final project?) {
            dropProjectOnGroup(context, project, group);
          }
        } else if (data is _GroupDrag) {
          if (_beforeId(data.groupId, drop) case final before?) {
            _moveGroup(data.groupId, before);
          }
        }
      },
      builder: (context, candidates, _) => Stack(
        clipBehavior: Clip.none,
        children: [
          AnimatedContainer(
            duration: Motion.fast,
            curve: Curves.easeOut,
            decoration: BoxDecoration(
              color: _drop == _Drop.onto ? palette.hover : null,
              borderRadius: BorderRadius.circular(Radii.control),
              border: Border.all(
                color: _drop == _Drop.onto
                    ? palette.signal
                    : const Color(0x00000000),
              ),
            ),
            child: _glowForGroup(context, group, header),
          ),
          if (_drop == _Drop.before || _drop == _Drop.after)
            Positioned(
              left: 0,
              right: 0,
              top: _drop == _Drop.before ? -1 : null,
              bottom: _drop == _Drop.after ? -1 : null,
              child: Container(
                height: 2,
                decoration: BoxDecoration(
                  color: palette.signal,
                  borderRadius: BorderRadius.circular(1),
                ),
              ),
            ),
        ],
      ),
    );
    // From the largest text sizes up, each level steps in half as far, so
    // names keep their width in a narrow drawer.
    final indent = (phone ? Space.s : Space.l) / (largeText(context) ? 2 : 1);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        target,
        AnimatedSize(
          duration: Motion.base,
          curve: Curves.easeOut,
          alignment: Alignment.topCenter,
          child: folded
              ? const SizedBox(width: double.infinity)
              : Padding(
                  padding: EdgeInsets.only(left: indent),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      for (final project in widget.projects)
                        widget.slot(project),
                      if (widget.projects.isEmpty)
                        Padding(
                          padding: const EdgeInsets.symmetric(
                            horizontal: Space.s,
                            vertical: Space.xs,
                          ),
                          child: Text(
                            'No projects',
                            style: TypeScale.of(context).caption
                                .copyWith(color: palette.textFaint),
                          ),
                        ),
                    ],
                  ),
                ),
        ),
      ],
    );
  }
}

/// A group's row, glowing when the group is highlighted.
Widget _glowForGroup(BuildContext context, ProjectGroup group, Widget row) =>
    Glow(
      store: AppScope.of(context).highlights,
      matches: (key) => key == 'project-group:${group.id}',
      child: row,
    );

/// A group's ⋯ at its row's end: a 44-point button by touch (always
/// there), a 20px one on a Mac's hover. Opens the group's menu under
/// itself.
class _GroupMore extends StatelessWidget {
  const _GroupMore({required this.group, required this.onMenu});

  final ProjectGroup group;
  final Future<void> Function({Offset? at}) onMenu;

  void _open(BuildContext context) {
    final box = context.findRenderObject();
    unawaited(
      onMenu(
        at: touchFirst(context) || box is! RenderBox || !box.hasSize
            ? null
            : box.localToGlobal(Offset(0, box.size.height)),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final label = '${group.name} options';
    if (touchFirst(context)) {
      return HeaderButton(
        inRow: true,
        label: label,
        onTap: () => _open(context),
        glyph: (color) => glyphWithText(
          context,
          ExtensionGlyph(
            icon: 'ellipsis',
            name: 'More',
            color: color,
            size: 20,
          ),
          size: 20,
        ),
      );
    }
    return _QuietPlus(
      tip: label,
      glyph: (color) => MoreGlyph(color: color),
      onTap: () => _open(context),
    );
  }
}

/// A project's row or heading, glowing when the project is highlighted.
Widget _glowFor(BuildContext context, Project project, Widget row) => Glow(
  store: AppScope.of(context).highlights,
  // A folder of it, too: folders have no heading of their own now.
  matches: (key) =>
      key == 'project:${project.id}' || key.startsWith('folder:${project.id}/'),
  child: row,
);

/// The "+" that asks Rivet for a new agent in [project].
_AskRivet _askForAgent(Project project) => _AskRivet(
  tip: 'New agent in ${project.name}',
  starter: 'Add an agent to ${project.name} that ',
  fallback: (context, close) =>
      CreateAgentForm(projectId: project.id, close: close),
  agentIn: project,
);

/// The focused project's name, heading the sidebar: a click, a right click
/// or its ⋯ opens the project's menu, as its row's does. Its ⋯ and +
/// on a Mac's hover, its ⋯ always by touch; its Files glyph while the pane
/// is open, and by touch always, in reach of a finger.
class _ProjectHeading extends StatefulWidget {
  const _ProjectHeading({required this.project});

  final Project project;

  @override
  State<_ProjectHeading> createState() => _ProjectHeadingState();
}

class _ProjectHeadingState extends State<_ProjectHeading> {
  Offset? _downAt;
  PointerDeviceKind? _downKind;
  var _menuOpen = false;

  Project get project => widget.project;

  Future<void> _menu({Offset? at}) async {
    setState(() => _menuOpen = true);
    try {
      await projectMenu(context, project, at: at);
    } finally {
      if (mounted) setState(() => _menuOpen = false);
    }
  }

  Offset? get _pointer =>
      _downKind == PointerDeviceKind.touch ||
          _downKind == PointerDeviceKind.stylus
      ? null
      : _downAt;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final touch = touchFirst(context);
    return _glowFor(
      context,
      project,
      Listener(
        onPointerDown: (event) {
          _downAt = event.position;
          _downKind = event.kind;
        },
        child: _Row(
          onTap: () => unawaited(_menu(at: _pointer)),
          onSecondaryTap: () => unawaited(_menu(at: _pointer)),
          builder: (context, hovered) => Row(
            children: [
              SizedBox(
                width: Space.l + 2,
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: FolderGlyph(color: palette.text),
                ),
              ),
              Expanded(
                child: Text(
                  project.name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TypeScale.of(context).label
                      .copyWith(color: palette.text),
                ),
              ),
              // A finger has no hover: the focused project keeps its Files
              // button in sight.
              if (touch && !isPhoneLayout(context) ||
                  filesShown(context, project.id)) ...[
                _FilesButton(
                  project: project,
                  shown: filesShown(context, project.id),
                ),
                const SizedBox(width: Space.xs),
              ],
              if (touch)
                _ProjectMore(project: project)
              else if (hovered || _menuOpen) ...[
                _askForAgent(project),
                const SizedBox(width: Space.xs),
                _ProjectMore(
                  project: project,
                  onOpen: () => setState(() => _menuOpen = true),
                  onClosed: () {
                    if (mounted) setState(() => _menuOpen = false);
                  },
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

/// Where a dragged agent would land on a row: before it, nested in it, or
/// after it.
enum _Drop { before, onto, after }

/// An agent's row: its dot, name, queued count and unseen marker, and a
/// disclosure when agents are nested under it. Drag it to move it; drop
/// another agent on its upper or lower edge to place that one before or
/// after it, or on its middle to nest it here.
class _AgentRow extends StatefulWidget {
  const _AgentRow({
    required this.agent,
    required this.projectId,
    this.folder = '',
    required this.selected,
    required this.onTap,
    required this.onReach,
    required this.gutter,
    required this.children,
    required this.siblings,
    this.inset = Space.l,
    this.pinOrder,
    this.onDoubleClick,
  });

  /// A pointer's double click (a pin's: its row in the tree).
  final VoidCallback? onDoubleClick;

  /// Set on a pin under Rivet: the pins' ids in order. Its second line is
  /// its role and project, it has no disclosure, and it drags only among
  /// the pins.
  final List<String>? pinOrder;

  final Agent agent;

  /// How far in its reports sit (none past the deepest level shown).
  final double inset;

  /// The place it's in: a project's id, or empty for the workspace.
  final String projectId;

  /// The folder its row names after its role ("Researcher · Ops"), where
  /// it differs from its lead's; empty for none.
  final String folder;
  final bool selected;
  final VoidCallback onTap;

  /// Its needs-you mark was clicked: opens its conversation at the oldest
  /// card waiting, however far back.
  final VoidCallback onReach;

  /// Keep room for the disclosure even without one.
  final bool gutter;

  /// The agents nested right under it.
  final List<_Node> children;

  /// Its siblings' ids in order, itself included.
  final List<String> siblings;

  @override
  State<_AgentRow> createState() => _AgentRowState();
}

class _AgentRowState extends State<_AgentRow> {
  /// Where the agent being dragged over this row would go.
  _Drop? _drop;

  /// Where and with what the row was last pressed: a right click's menu
  /// opens there, and a finger that holds and lets go without moving
  /// opens the row's menu.
  Offset? _downAt;
  PointerDeviceKind? _downKind;

  /// The press that started the drag, and where the drag is now: held still
  /// while the list scrolls under it, the drag looks again at what's under
  /// it ([_scrolledUnder]).
  PointerDownEvent? _down;
  Offset? _dragAt;
  Duration? _dragTime;

  /// This row is the one being dragged.
  var _dragging = false;

  /// Scrolls the list the row is in while a drag holds near its edges.
  EdgeDraggingAutoScroller? _scroller;

  /// Takes the Undo line away once its time is up.
  Timer? _moveEnds;

  Agent get agent => widget.agent;

  /// The move this row offers to undo, while it does.
  SidebarMove? get _moved {
    final move = _move.value;
    return !_pin &&
            move != null &&
            move.agentId == agent.id &&
            move.backend == AppScope.of(context) &&
            move.live
        ? move
        : null;
  }

  @override
  void initState() {
    super.initState();
    _move.addListener(_moveChanged);
    if (!_pin) _treeRows[agent.id] = this;
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final showed = _moveEnds != null;
    _timeMove();
    if (!showed && _moveEnds != null) _showMoved();
  }

  @override
  void didUpdateWidget(_AgentRow oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!_pin && oldWidget.agent.id != agent.id) {
      if (identical(_treeRows[oldWidget.agent.id], this)) {
        _treeRows.remove(oldWidget.agent.id);
      }
      _treeRows[agent.id] = this;
    }
    // The move came back from Claktory: the row is where it went now.
    final was = oldWidget.agent;
    if (_moveEnds != null &&
        (was.projectId != agent.projectId ||
            was.parentId != agent.parentId ||
            was.folderId != agent.folderId)) {
      _showMoved();
    }
  }

  /// Only the row that shows the move, or showed it, builds again.
  void _moveChanged() {
    final showed = _moveEnds != null;
    _timeMove();
    if (mounted && (showed || _moveEnds != null)) setState(() {});
    if (!showed && _moveEnds != null) _showMoved();
  }

  /// Scrolls the moved row into the middle of the list, Undo and all, once
  /// it's laid out where it went (in a project the drop just opened, say);
  /// a row in sight stays where it is.
  void _showMoved() {
    // After a project or agent opening under it has finished growing.
    _showing?.cancel();
    _showing = Timer(Motion.base + const Duration(milliseconds: 50), () {
      if (!mounted) return;
      final row = context.findRenderObject();
      final scrollable = Scrollable.maybeOf(context);
      final list = scrollable?.context.findRenderObject();
      if (row is! RenderBox || list is! RenderBox) return;
      if (!row.hasSize || !list.hasSize) return;
      final at = row.localToGlobal(Offset.zero) & row.size;
      final view = list.localToGlobal(Offset.zero) & list.size;
      if (at.top >= view.top && at.bottom <= view.bottom) return;
      unawaited(
        Scrollable.ensureVisible(
          context,
          duration: Motion.base,
          alignment: 0.5,
        ),
      );
    });
  }

  Timer? _showing;

  /// Where this row lies in its list and how long the list is, once laid
  /// out: what [revealInTree] waits on to stop changing.
  ({double top, double length})? layoutInList() {
    final box = context.findRenderObject();
    final position = Scrollable.maybeOf(context)?.position;
    if (box is! RenderBox || !box.hasSize || position == null) return null;
    final viewport = RenderAbstractViewport.maybeOf(box);
    if (viewport == null || !position.hasContentDimensions) return null;
    return (
      top: viewport.getOffsetToReveal(box, 0).offset,
      length: position.maxScrollExtent,
    );
  }

  /// Scrolls this row into the middle of its list and points at it once
  /// ([revealInTree]).
  Future<void> reveal({required bool still}) {
    final backend = AppScope.of(context);
    // Its own key: the pin it came from doesn't glow with it.
    backend.highlights.glow('tree:${agent.id}', [agentColor(agent.color)]);
    return Scrollable.ensureVisible(
      context,
      duration: still ? Duration.zero : Motion.base,
      curve: Curves.easeOut,
      alignment: 0.5,
    );
  }

  void _timeMove() {
    _moveEnds?.cancel();
    _moveEnds = null;
    final move = _moved;
    if (move == null) return;
    _moveEnds = Timer(move.until.difference(DateTime.now()), () {
      _moveEnds = null;
      if (_move.value == move) _move.value = null;
      if (mounted) setState(() {});
    });
  }

  bool get _pin => widget.pinOrder != null;

  bool get _open => widget.children.isNotEmpty && !agent.collapsed;

  _Drop _zone(Offset global) {
    final box = context.findRenderObject()! as RenderBox;
    final y = box.globalToLocal(global).dy / box.size.height;
    // Between pins only: nothing nests in a pin.
    if (_pin) return y < 0.5 ? _Drop.before : _Drop.after;
    if (y < 0.28) return _Drop.before;
    if (y > 0.72) return _Drop.after;
    return _Drop.onto;
  }

  /// The request that places [dragged] at [drop].
  ArrangeAgent _arrange(Agent dragged, _Drop drop) {
    final arrange = ArrangeAgent(agentId: dragged.id);
    switch (drop) {
      case _Drop.before:
        arrange
          ..parentId = agent.parentId
          ..beforeId = agent.id;
      case _Drop.onto:
        arrange.parentId = agent.id;
      case _Drop.after when _open:
        // Right under an open parent is its first child's place.
        final first = widget.children
            .map((child) => child.agent.id)
            .firstWhere((id) => id != dragged.id, orElse: () => '');
        arrange
          ..parentId = agent.id
          ..beforeId = first;
      case _Drop.after:
        final siblings = [
          for (final id in widget.siblings)
            if (id != dragged.id) id,
        ];
        final index = siblings.indexOf(agent.id);
        arrange
          ..parentId = agent.parentId
          ..beforeId = index + 1 < siblings.length ? siblings[index + 1] : '';
    }
    if (dragged.projectId != widget.projectId) {
      arrange.projectId = widget.projectId;
    }
    // Never its folder: where an agent works is changed in its settings,
    // not by a drag.
    return arrange;
  }

  /// Whether [dragged] may land here: not on itself, nor anywhere in what's
  /// nested under it.
  bool _accepts(String dragged) =>
      !_isOwn(dragged) && AppScope.of(context).workspace.agent(dragged) != null;

  /// This row is [dragged] itself or nested under it. Dropping here does
  /// nothing; the row still takes the drop, so it can't fall through to
  /// the place and move the agent out of where it is.
  bool _isOwn(String dragged) =>
      dragged == agent.id ||
      _descendants(
        AppScope.of(context).workspace.workspace.agents,
        dragged,
      ).contains(agent.id);

  /// The pin [dragged] goes before when dropped at [drop] on this pin
  /// ("" for last); null when that's where it is already.
  String? _pinBefore(String dragged, _Drop drop) {
    // Let go over itself: where it is.
    if (dragged == agent.id) return null;
    final order = widget.pinOrder!;
    final others = [
      for (final id in order)
        if (id != dragged) id,
    ];
    final at = others.indexOf(agent.id) + (drop == _Drop.after ? 1 : 0);
    final before = at < others.length ? others[at] : '';
    final now = order.indexOf(dragged);
    if (now < 0) return before;
    final current = now + 1 < order.length ? order[now + 1] : '';
    return before == current ? null : before;
  }

  /// Whether dropping [dragged] at [drop] here pins it: on a pin, or on
  /// the edge of a workspace agent's row (a gap in the top group). Onto
  /// Rivet's row is still the move to the workspace.
  bool _pins(Agent dragged, _Drop drop) {
    if (_pin) return true;
    return widget.projectId.isEmpty &&
        drop != _Drop.onto &&
        pinLabel(AppScope.of(context).workspace.workspace, dragged) != null;
  }

  /// What dropping [data] at [drop] does, for its feedback.
  String? _says(Object data, _Drop drop) {
    final backend = AppScope.of(context);
    if (data is _PinDrag) return null;
    final dragged = backend.workspace.agent(data as String);
    if (dragged == null) return null;
    if (_pins(dragged, drop)) {
      return _sayPin(backend.workspace.workspace, dragged);
    }
    return _sayDrop(
      backend.workspace.workspace,
      dragged,
      _arrange(dragged, drop),
    );
  }

  /// Whether this row takes [data]: a pin takes the pins (reordering) and
  /// any agent that can be pinned; any other row takes agents, as before.
  bool _takes(Object? data) {
    if (data is _PinDrag) return _pin;
    if (data is! String) return false;
    if (!_pin) return _accepts(data) || _isOwn(data);
    final dragged = AppScope.of(context).workspace.agent(data);
    return dragged != null &&
        pinLabel(AppScope.of(context).workspace.workspace, dragged) != null;
  }

  void _dropped(Object data, _Drop drop) {
    final backend = AppScope.of(context);
    final id = data is _PinDrag ? data.agentId : data as String;
    final dragged = backend.workspace.agent(id);
    if (dragged == null) return;
    if (_pin) {
      if (_pinBefore(id, drop) case final before?) {
        unawaited(pinAgentBefore(context, dragged, before));
      }
      return;
    }
    if (_isOwn(id)) return;
    if (_pins(dragged, drop)) {
      unawaited(
        pinAgentBefore(
          context,
          dragged,
          _firstPin(backend.workspace.workspace, dragged),
        ),
      );
      return;
    }
    _arrangeOrSay(context, dragged, _arrange(dragged, drop));
  }

  void _dragStarted() {
    _dragging = true;
    _touchDrag =
        _downKind == PointerDeviceKind.touch ||
        _downKind == PointerDeviceKind.stylus;
    sidebarDragging.value = true;
  }

  void _dragEnded(DraggableDetails details) {
    _dragDone();
    // A finger held the row and let go where it was: the row's menu.
    final at = _downAt;
    if (!_touchDrag || at == null) return;
    if ((details.offset - at).distance > kTouchSlop) return;
    unawaited(_agentMenu(context, agent, pinRow: _pin));
  }

  void _dragDone() {
    if (!_dragging) return;
    _dragging = false;
    _dropSays.value = null;
    sidebarDragging.value = false;
    _scroller?.stopAutoScroll();
    _scroller = null;
    _dragAt = null;
  }

  /// While a drag holds within [_edge] of the top or bottom of the list
  /// this row is in, the list scrolls that way, so the pins under Rivet
  /// can be reached from a project far down. Over anything outside the
  /// list (the top group above it, on a Mac) it doesn't.
  void _autoScroll(DragUpdateDetails details) {
    _dragAt = details.globalPosition;
    _dragTime = details.sourceTimeStamp;
    final scrollable = Scrollable.maybeOf(context);
    final box = scrollable?.context.findRenderObject();
    if (scrollable == null || box is! RenderBox || !box.hasSize) return;
    final view = box.localToGlobal(Offset.zero) & box.size;
    if (!view.contains(details.globalPosition)) {
      _scroller?.stopAutoScroll();
      return;
    }
    _scroller ??= EdgeDraggingAutoScroller(
      scrollable,
      velocityScalar: 20,
      onScrollViewScrolled: _scrolledUnder,
    );
    _scroller!.startAutoScrollIfNecessary(_edgeZone(details.globalPosition));
  }

  static const _edge = 32.0;

  /// The list moved under a drag held still: the drag moves where it is,
  /// so what's under it now says what a drop there would do, takes the
  /// drop, and keeps the list scrolling while it rests at an edge (a drag
  /// looks at what's under it, and the list at the drag, only when the
  /// pointer moves).
  void _scrolledUnder() {
    final down = _down;
    final at = _dragAt;
    if (!_dragging || down == null || at == null) return;
    GestureBinding.instance.handlePointerEvent(
      PointerMoveEvent(
        pointer: down.pointer,
        device: down.device,
        kind: down.kind,
        buttons: down.buttons,
        position: at,
        timeStamp: _dragTime ?? down.timeStamp,
        synthesized: true,
      ),
    );
    _scroller?.startAutoScrollIfNecessary(_edgeZone(at));
  }

  Rect _edgeZone(Offset at) =>
      Rect.fromCenter(center: at, width: 1, height: _edge * 2);

  @override
  void dispose() {
    if (identical(_treeRows[agent.id], this)) _treeRows.remove(agent.id);
    // Scrolled away mid-drag: what the drag set doesn't stay set.
    _dragDone();
    _move.removeListener(_moveChanged);
    _moveEnds?.cancel();
    _showing?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final workspace = backend.workspace.workspace;
    // A pin, just pinned from a menu, comes into view.
    if (_pin && justPinned.value == agent.id) {
      justPinned.value = null;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) {
          unawaited(
            Scrollable.ensureVisible(
              context,
              duration: Motion.base,
              alignmentPolicy: ScrollPositionAlignmentPolicy.keepVisibleAtEnd,
            ),
          );
        }
      });
    }
    // It glows for itself, and for what's folded under it (the pins left
    // out while they're in sight).
    final pinned = _pinsStay(context) ? pinnedIds(workspace) : const <String>{};
    final stands = {
      agent.id,
      if (agent.collapsed)
        for (final hidden in _all(widget.children))
          if (!pinned.contains(hidden.id)) hidden.id,
    };
    final shown = workspace.selectedAgentId;
    final row = Glow(
      store: backend.highlights,
      matches: (key) =>
          (_pin && key == 'pin:${agent.id}') ||
          (!_pin && key == 'tree:${agent.id}') ||
          matchesAgents(key, stands, shownAgentId: shown),
      child: _row(palette, backend),
    );
    final draggable = _SidebarDraggable<Object>(
      data: _pin ? _PinDrag(agent.id) : agent.id,
      dragAnchorStrategy: pointerDragAnchorStrategy,
      onDragStarted: _dragStarted,
      onDragUpdate: _autoScroll,
      onDragEnd: _dragEnded,
      feedback: _DragFeedback(name: agent.name, palette: palette),
      childWhenDragging: Opacity(opacity: 0.4, child: row),
      child: row,
    );
    final target = DragTarget<Object>(
      onWillAcceptWithDetails: (details) => _takes(details.data),
      onMove: (details) {
        final data = details.data;
        // Another kind of drag (a project's), or a pin over a tree row.
        if (!_takes(data)) return;
        if (data is String && !_pin && !_accepts(data)) {
          _dropSays.value = null;
          return;
        }
        final drop = _zone(details.offset);
        _dropSays.value = _says(data, drop);
        if (drop != _drop) {
          // By touch, a tick each time the slot changes.
          if (_touchDrag && (_pin || _drop != null)) {
            unawaited(HapticFeedback.selectionClick());
          }
          setState(() => _drop = drop);
        }
      },
      onLeave: (data) {
        if (!_takes(data)) return;
        _dropSays.value = null;
        setState(() => _drop = null);
      },
      onAcceptWithDetails: (details) {
        _dropSays.value = null;
        final drop = _drop ?? _zone(details.offset);
        setState(() => _drop = null);
        _dropped(details.data, drop);
      },
      builder: (context, _, _) => Stack(
        clipBehavior: Clip.none,
        children: [
          // Nesting: the row is ringed, like a place taking a drop.
          AnimatedContainer(
            duration: Motion.fast,
            curve: Curves.easeOut,
            decoration: BoxDecoration(
              borderRadius: BorderRadius.circular(Radii.control),
              border: Border.all(
                color: _drop == _Drop.onto
                    ? palette.signal
                    : const Color(0x00000000),
              ),
            ),
            child: draggable,
          ),
          // Between rows: a signal line where it would go, indented to the
          // level it would land at.
          if (_drop == _Drop.before || _drop == _Drop.after)
            Positioned(
              left: _drop == _Drop.after && _open ? widget.inset : 0,
              right: 0,
              top: _drop == _Drop.before ? -1 : null,
              bottom: _drop == _Drop.after ? -1 : null,
              child: Container(
                height: 2,
                decoration: BoxDecoration(
                  color: palette.signal,
                  borderRadius: BorderRadius.circular(1),
                ),
              ),
            ),
        ],
      ),
    );
    return Listener(
      onPointerDown: (event) {
        _downAt = event.position;
        _downKind = event.kind;
        _down = event;
      },
      child: Semantics(
        customSemanticsActions: _actions(workspace),
        child: target,
      ),
    );
  }

  /// Pin or Unpin, and on a pin Move up and Move down, for VoiceOver (the
  /// row's menu otherwise).
  Map<CustomSemanticsAction, VoidCallback> _actions(Workspace workspace) {
    final pin = pinLabel(workspace, agent);
    return {
      if (_moved != null)
        const CustomSemanticsAction(label: 'Undo'): () =>
            undoSidebarMove(context),
      if (pin != null)
        CustomSemanticsAction(label: pin): () =>
            unawaited(togglePin(context, agent)),
      if (_pin && pin != null) ...{
        const CustomSemanticsAction(label: 'Move up'): ?movePin(
          context,
          agent,
          -1,
        ),
        const CustomSemanticsAction(label: 'Move down'): ?movePin(
          context,
          agent,
          1,
        ),
      },
    };
  }

  Widget _row(Palette palette, Backend backend) {
    // A collapsed agent speaks for the agents hidden under it: it pulses
    // while one works and is marked while one has news.
    // Pinned agents folded under it are left out while the pins are in
    // sight.
    final pinned = _pinsStay(context)
        ? pinnedIds(backend.workspace.workspace)
        : const <String>{};
    final hidden = agent.collapsed
        ? [
            for (final other in _all(widget.children))
              if (!pinned.contains(other.id)) other,
          ]
        : const <Agent>[];
    final working = atWork(agent) || hidden.any(atWork);
    // Held up by usage limits or its computer being offline: its line under
    // the name says what it waits for, in place of its role.
    final wait = agentWaitLine(agent, backend.workspace.workspace);
    // A run ended since the person last opened the agent: its name stands
    // out and a dot in its color sits at the end of the row, until they
    // open it.
    final unseen = agent.unseen || hidden.any((other) => other.unseen);
    // Something in its conversation (or a folded agent's) waits for the
    // person's answer: a count in signal takes the dot's place.
    final waiting = waitingIn([agent, ...hidden]);
    final stands = unseen || waiting > 0;
    final color = agentColor(agent.color);
    // A pin's second line: its role (or wait), then its project.
    final project = _pin
        ? projectById(backend.workspace.workspace, agent.projectId)?.name ?? ''
        : '';
    return _Row(
      // Taller with a role or a wait, for its line under the name; a pin
      // always has its project, on two lines at the largest text.
      height: _pin
          ? (largeText(context) ? 56 : 40)
          : agent.role.isEmpty &&
                wait.isEmpty &&
                widget.folder.isEmpty &&
                _moved == null
          ? 32
          : 40,
      selected: widget.selected,
      onTap: widget.onTap,
      onDoubleClick: widget.onDoubleClick,
      onSecondaryTap: () => unawaited(
        _agentMenu(
          context,
          agent,
          pinRow: _pin,
          at:
              _downKind == PointerDeviceKind.touch ||
                  _downKind == PointerDeviceKind.stylus
              ? null
              : _downAt,
        ),
      ),
      // From the keyboard, under the row's start, as a menu bar's would.
      onMenuKey: () {
        final box = context.findRenderObject();
        unawaited(
          _agentMenu(
            context,
            agent,
            pinRow: _pin,
            at: box is RenderBox && box.hasSize
                ? box.localToGlobal(Offset(Space.l, box.size.height))
                : null,
          ),
        );
      },
      // A finger's hold picks the row up; let go there, it's the menu.
      holdForMenu: false,
      // While it (or an agent folded under it) works, a wave of its color
      // sweeps across the row; it says so plainer than a pulse.
      underlay: working
          ? WorkingWave(color: color, radius: Radii.control - 1)
          : null,
      builder: (context, hovered) {
        final nameStyle = TypeScale.of(context).body.copyWith(
          color: widget.selected || hovered || stands
              ? palette.text
              : palette.textMuted,
          fontWeight: stands
              ? FontWeight.w600
              : widget.selected
              ? FontWeight.w500
              : FontWeight.w400,
        );
        // By touch a move's line goes under the whole row, from the
        // character's edge, with Undo after it: in a narrow sidebar beside
        // a badge, the name's column would break its words.
        final movedUnder = touchFirst(context) ? _moved?.says : null;
        final row = Row(
          children: [
            if (widget.gutter)
              SizedBox(
                // On a phone, wide enough for a fingertip, the row's height.
                width: touchFirst(context)
                    ? _phoneAvatar(context)
                    : Space.m + 2,
                child: widget.children.isEmpty
                    ? null
                    : Semantics(
                        button: true,
                        label: agent.collapsed
                            ? "Show ${agent.name}'s reports"
                            : "Hide ${agent.name}'s reports",
                        child: GestureDetector(
                          behavior: HitTestBehavior.opaque,
                          onTap: () => fireAndLog(
                            backend.setAgentCollapsed(
                              agent.id,
                              !agent.collapsed,
                            ),
                          ),
                          child: Align(
                            alignment: Alignment.centerLeft,
                            child: AnimatedRotation(
                              turns: agent.collapsed ? 0 : 0.25,
                              duration: Motion.fast,
                              curve: Curves.easeOut,
                              child: Chevron(
                                color: hovered
                                    ? palette.textMuted
                                    : palette.textFaint,
                                down: false,
                              ),
                            ),
                          ),
                        ),
                      ),
              ),
            // The agent itself, living: its own mood, not its hidden agents'
            // (the wave and the unseen mark speak for those).
            Padding(
              padding: const EdgeInsets.only(right: Space.s - 2),
              child: AgentCharacter(
                agent: agent,
                size: touchFirst(context) ? _phoneAvatar(context) : 24,
                live: true,
              ),
            ),
            Expanded(
              child: _QuietAfterName(
                count: agent.quietWaiting,
                about: quietWaitingAbout(agent),
                name: _pin
                    ? Semantics(
                        label: [
                          agent.name,
                          if (wait.isNotEmpty)
                            wait
                          else if (agent.role.isNotEmpty)
                            agent.role,
                          if (project.isNotEmpty) 'in $project',
                          'pinned',
                        ].join(', '),
                        child: ExcludeSemantics(
                          child: _PinName(
                            name: agent.name,
                            role: wait.isEmpty ? agent.role : wait,
                            wait: wait.isNotEmpty,
                            project: project,
                            style: nameStyle,
                            roleColor: widget.selected || hovered
                                ? palette.textMuted
                                : palette.textFaint,
                          ),
                        ),
                      )
                    : _NameOverRole(
                        name: agent.name,
                        role: movedUnder != null
                            ? ''
                            : wait.isEmpty
                            ? agent.role
                            : wait,
                        // What it waits for says it all: no folder beside.
                        folder: wait.isEmpty && movedUnder == null
                            ? widget.folder
                            : '',
                        moved: movedUnder == null ? _moved?.says : null,
                        onUndo: () => undoSidebarMove(context),
                        wait: wait.isNotEmpty && movedUnder == null,
                        style: nameStyle,
                        roleColor: widget.selected || hovered
                            ? palette.textMuted
                            : palette.textFaint,
                      ),
                nameText: agent.name,
                nameStyle: nameStyle,
              ),
            ),
            // Whom it reports to, for VoiceOver: what the nesting shows, and
            // an admin lead (Rivet) the nesting can't. Not on a pin, which
            // isn't nested and says only what it shows.
            if (!_pin)
              if (backend.workspace.agent(agent.leadId) case final lead?)
                Semantics(
                  label: 'reports to ${lead.name}',
                  child: const SizedBox(),
                ),
            // Held up by usage limits: Try now (or Sign in…) under the
            // pointer, to ask again without opening it. Its conversation
            // has it too, by touch as well. A computer comes back by itself.
            if (wait.isNotEmpty &&
                !agent.waitsForComputer &&
                hovered &&
                !touchFirst(context))
              Padding(
                padding: const EdgeInsets.only(left: Space.xs),
                child: TryNow(wait: wait, waiting: agent.id),
              ),
            if (agent.queuedMessages > 0)
              Text(
                '${agent.queuedMessages}',
                style: TypeScale.of(context).caption
                    .copyWith(color: palette.textFaint),
              ),
            if (waiting > 0)
              GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTap: widget.onReach,
                child: MouseRegion(
                  cursor: SystemMouseCursors.click,
                  child: _needsYou(waitingLabel(agent.name, waiting), waiting),
                ),
              )
            // A status mark, not the agent's identity: it stays a dot.
            else if (unseen)
              Padding(
                padding: const EdgeInsets.only(left: Space.s, right: Space.xs),
                child: Semantics(
                  label: '${agent.name} has something new',
                  child: Dot(
                    color: agentColor(agent.color),
                    size: _dotSize(context),
                  ),
                ),
              ),
            // On a phone, its reports' disclosure at the row's end, a
            // fingertip wide: right while they're folded, down while shown.
            if (isPhoneLayout(context) && widget.children.isNotEmpty)
              Semantics(
                button: true,
                label: agent.collapsed
                    ? "Show ${agent.name}'s reports"
                    : "Hide ${agent.name}'s reports",
                child: GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onTap: () => fireAndLog(
                    backend.setAgentCollapsed(agent.id, !agent.collapsed),
                  ),
                  child: SizedBox(
                    width: Touch.target - Space.s,
                    child: Center(
                      child: AnimatedRotation(
                        turns: agent.collapsed ? 0 : 0.25,
                        duration: Motion.fast,
                        curve: Curves.easeOut,
                        child: _disclosure(context, palette.textFaint),
                      ),
                    ),
                  ),
                ),
              ),
          ],
        );
        if (movedUnder == null) return row;
        return Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            row,
            Padding(
              padding: EdgeInsets.only(
                left: widget.gutter ? _phoneAvatar(context) : 0,
              ),
              child: Wrap(
                crossAxisAlignment: WrapCrossAlignment.center,
                spacing: Space.s,
                children: [
                  Text(
                    movedUnder,
                    style: TypeScale.of(context).caption
                        .copyWith(height: 1.25, color: palette.textMuted),
                  ),
                  _UndoTarget(onUndo: () => undoSidebarMove(context)),
                ],
              ),
            ),
          ],
        );
      },
    );
  }
}

/// A row's [name] with how many quiet messages wait for its agent at its
/// end ("4 quiet", faint), only while the name has room for both: the count
/// gives way first, VoiceOver still saying it.
class _QuietAfterName extends StatelessWidget {
  const _QuietAfterName({
    required this.count,
    required this.about,
    required this.name,
    required this.nameText,
    required this.nameStyle,
  });

  final int count;
  final String about;
  final Widget name;
  final String nameText;
  final TextStyle nameStyle;

  @override
  Widget build(BuildContext context) {
    if (count == 0) return name;
    final quiet = TypeScale.of(context).caption
        .copyWith(color: Palette.of(context).textFaint);
    final scaler = MediaQuery.textScalerOf(context);
    double width(String text, TextStyle style) {
      final painter = TextPainter(
        text: TextSpan(text: text, style: style),
        textDirection: TextDirection.ltr,
        textScaler: scaler,
        maxLines: 1,
      )..layout();
      final w = painter.width;
      painter.dispose();
      return w;
    }

    final words = quietWaitingShort(count);
    return LayoutBuilder(
      builder: (context, box) {
        final fits =
            width(nameText, nameStyle) + Space.s + width(words, quiet) <=
            box.maxWidth;
        return Semantics(
          // Read after the name, shown or not.
          label: about,
          child: Row(
            children: [
              Expanded(child: name),
              if (fits)
                Padding(
                  padding: const EdgeInsets.only(left: Space.s),
                  child: ExcludeSemantics(
                    child: Text(words, maxLines: 1, style: quiet),
                  ),
                ),
            ],
          ),
        );
      },
    );
  }
}

/// An agent's character, or a pipe's portal, on a phone: 32pt, 28 in the
/// drawer ([DenseList]).
double _phoneAvatar(BuildContext context) => DenseList.of(context) ? 28 : 32;

/// A row's name over its role (or how it's doing): [NameOverRole] on a
/// Mac; on a phone the phone's type, the role at 13pt rather than 11.
class _NameOverRole extends StatelessWidget {
  const _NameOverRole({
    required this.name,
    required this.role,
    required this.style,
    required this.roleColor,
    this.folder = '',
    this.moved,
    this.onUndo,
    this.wait = false,
  });

  final String name;
  final String role;
  final TextStyle style;
  final Color roleColor;

  /// [role] is what the agent waits for: by touch, where the row grows
  /// with its text, it wraps whole rather than losing its end (until
  /// when), in a sidebar however narrow.
  final bool wait;

  /// What a move just did ("Now reports to Bruno"), shown with Undo in
  /// place of its role while it can be undone.
  final String? moved;
  final VoidCallback? onUndo;

  /// The folder it works in, after its role with a folder glyph, cut
  /// before the role is; empty for none.
  final String folder;

  @override
  Widget build(BuildContext context) {
    if (moved case final moved?) return _withUndo(context, moved);
    if (folder.isNotEmpty) return _withFolder(context);
    if (!touchFirst(context)) {
      return NameOverRole(
        name: name,
        role: role,
        style: style,
        roleColor: roleColor,
      );
    }
    final text = Text(
      name,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: role.isEmpty ? style : style.copyWith(height: 1.25),
    );
    if (role.isEmpty) return text;
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        text,
        Text(
          role,
          maxLines: wait ? null : 1,
          overflow: wait ? null : TextOverflow.ellipsis,
          style: TypeScale.of(context).caption
              .copyWith(height: 1.25, color: roleColor),
        ),
      ],
    );
  }
}

extension on _NameOverRole {
  /// Its name over "Now reports to Bruno · Undo": the words cut, never Undo.
  /// By touch the row says it under itself instead, with a finger's Undo
  /// ([_UndoTarget]).
  Widget _withUndo(BuildContext context, String moved) {
    final palette = Palette.of(context);
    final small = roleStyle(palette.textMuted);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          name,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: style.copyWith(height: 1.25),
        ),
        Row(
          children: [
            Flexible(
              child: Text(
                '$moved · ',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                softWrap: false,
                style: small.copyWith(color: palette.textMuted),
              ),
            ),
            Semantics(
              button: true,
              label: 'Undo',
              excludeSemantics: true,
              onTap: onUndo,
              child: Pressable(
                onTap: onUndo,
                builder: (context, hovered) => Text(
                  'Undo',
                  maxLines: 1,
                  softWrap: false,
                  style: small.copyWith(
                    color: palette.text,
                    fontWeight: FontWeight.w500,
                    decoration: hovered ? TextDecoration.underline : null,
                  ),
                ),
              ),
            ),
          ],
        ),
      ],
    );
  }

  /// Its name over its role and folder: "Researcher · [folder] Ops", the
  /// folder cut first, then the role, never the name. VoiceOver reads
  /// "works in Ops" after the role.
  Widget _withFolder(BuildContext context) {
    final touch = touchFirst(context);
    final small = touch
        ? TypeScale.of(context).caption.copyWith(height: 1.25, color: roleColor)
        : roleStyle(roleColor);
    final scaler = MediaQuery.textScalerOf(context);
    // 12px on a Mac; with the text by touch.
    final glyph = touch ? scaler.scale(12) : 12.0;
    Text line(String text) => Text(
      text,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      softWrap: false,
      style: small,
    );
    final tag = Semantics(
      label: 'works in $folder',
      child: ExcludeSemantics(
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            SizedBox.square(
              dimension: glyph,
              child: FolderGlyph(color: roleColor),
            ),
            const SizedBox(width: 3),
            Flexible(child: line(folder)),
          ],
        ),
      ),
    );
    final second = role.isEmpty
        ? tag
        : LayoutBuilder(
            builder: (context, box) {
              final painter = TextPainter(
                text: TextSpan(text: '$role · ', style: small),
                textDirection: TextDirection.ltr,
                textScaler: scaler,
                maxLines: 1,
              )..layout();
              final before = painter.width;
              painter.dispose();
              // Room for the role whole and a little of the folder: both,
              // the folder cut. Else the role alone, cut.
              if (before + glyph + 3 + scaler.scale(24) > box.maxWidth) {
                return Semantics(
                  label: '$role, works in $folder',
                  child: ExcludeSemantics(child: line(role)),
                );
              }
              return Row(
                children: [
                  Text('$role · ', maxLines: 1, softWrap: false, style: small),
                  Flexible(child: tag),
                ],
              );
            },
          );
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          name,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: style.copyWith(height: 1.25),
        ),
        second,
      ],
    );
  }
}

/// A moved row's Undo by touch: after its words, its own word at their
/// start, a finger's target.
class _UndoTarget extends StatelessWidget {
  const _UndoTarget({required this.onUndo});

  final VoidCallback onUndo;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Semantics(
      button: true,
      label: 'Undo',
      excludeSemantics: true,
      onTap: onUndo,
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: onUndo,
        child: ConstrainedBox(
          constraints: BoxConstraints(
            minWidth: Metrics.of(context).target,
            minHeight: Metrics.of(context).target,
          ),
          child: Padding(
            padding: const EdgeInsets.only(right: Space.s),
            child: Align(
              alignment: Alignment.centerLeft,
              widthFactor: 1,
              child: Text(
                'Undo',
                style: TypeScale.of(context).body
                    .copyWith(color: palette.text, fontWeight: FontWeight.w500),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// Every agent in [nodes] and nested under them.
List<Agent> _all(List<_Node> nodes) => [
  for (final node in nodes) ...[node.agent, ..._all(node.children)],
];

/// What follows the pointer while an agent is dragged.
class _DragFeedback extends StatelessWidget {
  const _DragFeedback({required this.name, required this.palette});

  final String name;
  final Palette palette;

  @override
  Widget build(BuildContext context) {
    final type = TypeScale.of(context);
    final width = MediaQuery.sizeOf(context).width;
    return Transform.translate(
      offset: const Offset(8, -14),
      // Kept on the screen: grabbed far to the right on a phone, it moves
      // left rather than run off its edge, and wraps past its width.
      child: _OnScreen(
        width: width,
        child: ConstrainedBox(
          constraints: BoxConstraints(
            maxWidth: math.max(0, width - 2 * Space.s),
          ),
          child: _feedback(type),
        ),
      ),
    );
  }

  /// What letting go there does, under the name, while it changes who
  /// the agent reports to ("Reports to Mike", "Reports to no one"); nothing
  /// for a plain reorder.
  Widget _feedback(TypeScale type) => ValueListenableBuilder<String?>(
    valueListenable: _dropSays,
    builder: (context, says, _) => Container(
      constraints: const BoxConstraints(minHeight: 28),
      padding: EdgeInsets.symmetric(
        horizontal: Space.m,
        vertical: says == null ? 0 : Space.xs,
      ),
      decoration: BoxDecoration(
        color: palette.sidebar,
        borderRadius: BorderRadius.circular(Radii.control),
        border: Border.all(
          color: says == null ? palette.hairline : palette.signal,
        ),
        boxShadow: floatingShadow,
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        mainAxisAlignment: MainAxisAlignment.center,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            name,
            style: type.body.copyWith(
              color: palette.text,
              decoration: TextDecoration.none,
            ),
          ),
          if (says != null)
            Text(
              says,
              style: type.caption.copyWith(
                color: palette.signal,
                fontWeight: FontWeight.w500,
                decoration: TextDecoration.none,
              ),
            ),
        ],
      ),
    ),
  );
}

/// Paints [child] moved left as far as it takes to end inside the screen
/// ([width] wide, less a margin), wherever the drag has put it.
class _OnScreen extends SingleChildRenderObjectWidget {
  const _OnScreen({required this.width, required super.child});

  final double width;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderOnScreen(width);

  @override
  void updateRenderObject(BuildContext context, _RenderOnScreen render) =>
      render.width = width;
}

class _RenderOnScreen extends RenderProxyBox {
  _RenderOnScreen(this._width);

  double _width;
  set width(double value) {
    if (value == _width) return;
    _width = value;
    markNeedsPaint();
  }

  /// How far it was moved left when last painted.
  double _shift = 0;

  @override
  void paint(PaintingContext context, Offset offset) {
    final child = this.child;
    if (child == null) return;
    final left = localToGlobal(Offset.zero).dx;
    final over = left + size.width - (_width - Space.s);
    _shift = over <= 0 ? 0 : math.min(over, math.max(0, left - Space.s));
    context.paintChild(child, offset - Offset(_shift, 0));
  }

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) =>
      false;

  @override
  void applyPaintTransform(RenderBox child, Matrix4 transform) {
    transform.translateByDouble(-_shift, 0, 0, 1);
  }
}

/// What the drop under the dragged agent would do to its lead, for its
/// feedback; null while it only reorders.
final _dropSays = ValueNotifier<String?>(null);

/// What [arrange] does to [dragged]'s place in the hierarchy, said plainly,
/// with the agents under it that come along: "Reports to Mike · its 3
/// agents come too", "Reports to no one", "Moves to Claktory" into another
/// project's top level; null when it's only a reorder among the same agents.
String? _sayDrop(Workspace workspace, Agent dragged, ArrangeAgent arrange) {
  final change = _leadChange(workspace, dragged, arrange);
  if (change == null) return null;
  final under = _descendants(workspace.agents, dragged.id).length;
  return switch (under) {
    0 => change,
    1 => '$change · its 1 agent comes too',
    _ => '$change · its $under agents come too',
  };
}

String? _leadChange(Workspace workspace, Agent dragged, ArrangeAgent arrange) {
  final across = _across(dragged, arrange);
  if (arrange.parentId.isNotEmpty) {
    return arrange.parentId == dragged.parentId && !across
        ? null
        : 'Reports to ${_nameOf(workspace, arrange.parentId)}';
  }
  if (across) {
    return 'Moves to ${projectById(workspace, arrange.projectId)?.name ?? 'the workspace'}';
  }
  return dragged.parentId.isEmpty ? null : 'Reports to no one';
}

String _nameOf(Workspace workspace, String id) =>
    workspace.agents.where((a) => a.id == id).firstOrNull?.name ?? '';

/// Whether [arrange] takes [dragged] into another project, or out of any.
bool _across(Agent dragged, ArrangeAgent arrange) =>
    arrange.hasProjectId() && arrange.projectId != dragged.projectId;

/// Whom [dragged] reports to once [arrange] is done: the agent it's nested
/// under; at the top level, an admin agent from elsewhere it reported to
/// already, else no one.
Agent? _leadAfter(Workspace workspace, Agent dragged, ArrangeAgent arrange) {
  Agent? agent(String id) =>
      workspace.agents.where((a) => a.id == id).firstOrNull;
  if (arrange.parentId.isNotEmpty) return agent(arrange.parentId);
  final to = arrange.hasProjectId() ? arrange.projectId : dragged.projectId;
  final lead = agent(dragged.leadId);
  return lead != null && lead.projectId != to && isAdminAgent(lead)
      ? lead
      : null;
}

/// What the moved row says for [sidebarMoveTime] after [arrange]: "Now in
/// Bakery" into another project, "Now reports to Bruno" (or "to no one")
/// otherwise; null after a plain reorder.
String? _saysMoved(Workspace workspace, Agent dragged, ArrangeAgent arrange) {
  if (_leadChange(workspace, dragged, arrange) == null) return null;
  if (_across(dragged, arrange) && arrange.projectId.isNotEmpty) {
    return 'Now in ${projectById(workspace, arrange.projectId)?.name ?? ''}';
  }
  final lead = _leadAfter(workspace, dragged, arrange);
  return 'Now reports to ${lead?.name ?? 'no one'}';
}

/// How long a moved row offers Undo.
const sidebarMoveTime = Duration(seconds: 8);

/// A move just made in the sidebar, which Undo can still put back: its row
/// says what changed ([says]) until [until].
@immutable
class SidebarMove {
  const SidebarMove({
    required this.backend,
    required this.agentId,
    required this.name,
    required this.says,
    required this.token,
    required this.until,
  });

  /// The Claktory it was made in: only its sidebar offers Undo.
  final Backend backend;
  final String agentId;
  final String name;

  /// "Now reports to Bruno", "Now in Bakery".
  final String says;
  final String token;
  final DateTime until;

  bool get live => DateTime.now().isBefore(until);
}

final _move = ValueNotifier<SidebarMove?>(null);

/// The move Undo would put back, while it can (the iPad's ⌘ menu lists Undo
/// Move then; a phone whose drawer closed keeps Undo at its foot).
ValueListenable<SidebarMove?> get sidebarMove => _move;

/// Puts back the last move made in the sidebar, if it's still offered; a
/// refusal ("The list changed…") says why.
void undoSidebarMove(BuildContext context) {
  final move = _move.value;
  final backend = AppScope.of(context);
  if (move == null || move.backend != backend) return;
  _move.value = null;
  if (!move.live) return;
  backend.restoreArrangement(move.token).catchError((Object error) {
    if (!context.mounted || error is! RequestFailure) return;
    unawaited(
      showModal(
        context,
        (context, close) => _Refused(
          title: "Couldn't move ${move.name} back",
          why: error.message,
          close: close,
        ),
      ),
    );
  }, test: (error) => error is RequestFailure);
}

/// The confirm before [dragged] moves into another project, or out of any:
/// its title, then each effect that applies.
({String title, List<String> points}) moveEffects(
  Workspace workspace,
  Agent dragged,
  ArrangeAgent arrange,
  ArrangePreview preview,
) {
  Agent? agent(String id) =>
      workspace.agents.where((a) => a.id == id).firstOrNull;
  final under = _descendants(workspace.agents, dragged.id);
  final moving = [
    dragged,
    for (final other in workspace.agents)
      if (under.contains(other.id)) other,
  ];
  final several = moving.length > 1;
  final name = nameInText(dragged.name);
  final from = projectById(workspace, dragged.projectId);
  final to = projectById(workspace, arrange.projectId);
  final fromName = from == null ? '' : nameInText(from.name);
  final toName = to == null ? '' : nameInText(to.name);
  final it = several ? 'They' : 'It';

  final others = [for (final other in moving.skip(1)) nameInText(other.name)];
  final along = switch (others.length) {
    0 => null,
    1 => 'The agent under it moves too: ${others.single}.',
    <= 3 => 'The ${others.length} agents under it move too: ${_and(others)}.',
    _ =>
      'The ${others.length} agents under it move too: '
          '${others.take(3).join(', ')} and ${others.length - 3} more.',
  };

  // Where each works now: a folder of its project, the project's own, or
  // the workspace.
  String? folderName(Agent agent) {
    final project = projectById(workspace, agent.projectId);
    if (project == null) return null;
    final folder = project.folders
        .where((folder) => folder.id == agent.folderId)
        .firstOrNull;
    return folder == null ? null : nameInText(folder.name);
  }

  final folders = <String>{for (final agent in moving) folderName(agent) ?? ''}
      .toList();
  String owner(String folder) => folder.isNotEmpty
      ? "$folder's"
      : from == null
      ? 'the workspace'
      : "$fromName's";
  final insteadOf = _and([
    for (final folder in folders)
      folder.isNotEmpty
          ? folder
          : from == null
          ? 'the workspace folder'
          : "$fromName's",
  ]);
  final workIn = to == null
      ? "$it'll work in the workspace folder instead of $insteadOf."
      : "$it'll work in $toName's folder, ${shortPath(to.path)}, instead of "
            '$insteadOf.';
  final owners = [for (final folder in folders) owner(folder)];
  final files = owners.length == 1 && owners.single == 'the workspace'
      ? '${several ? 'Their' : 'Its'} files stay in the workspace folder.'
      : '${several ? 'Their' : 'Its'} files stay in ${_and(owners)} '
            '${owners.length == 1 ? 'folder' : 'folders'}.';

  final staying = {for (final agent in moving) agent.id};
  bool othersIn(String projectId) => workspace.agents.any(
    (agent) => agent.projectId == projectId && !staying.contains(agent.id),
  );
  final message = isAdminAgent(dragged)
      ? null
      : to == null
      ? '$it can then message only Rivet and other agents outside projects.'
      : othersIn(dragged.projectId) || othersIn(to.id)
      ? '$it can then message only agents in $toName.'
      : null;

  final lead = _leadAfter(workspace, dragged, arrange);
  final reports =
      '$name will report to ${lead == null ? 'no one' : nameInText(lead.name)}.';

  final pipes = [
    for (final handover in preview.handovers)
      if (workspace.pipes.where((p) => p.id == handover.pipeId).firstOrNull
          case final pipe?)
        _handoverLine(
          agent(handover.agentId)?.name ?? '',
          pipe,
          agent(handover.nextLeadId)?.name ?? '',
        ),
  ];

  final working = [
    for (final agent in moving)
      if (atWork(agent)) nameInText(agent.name),
  ];
  final where = to == null ? 'the workspace' : toName;
  final busy = working.isEmpty
      ? null
      : working.length == 1
      ? '${working.single} is working now and carries on in $where from its '
            'next step.'
      : '${_and(working)} are working now and carry on in $where from their '
            'next step.';

  return (
    title: to == null
        ? 'Move $name out of $fromName?'
        : 'Move $name to $toName?',
    points: [
      if (to == null) reports,
      ?along,
      workIn,
      ?message,
      files,
      if (to != null) reports,
      ...pipes,
      ?busy,
    ],
  );
}

/// "Speedwagon stops answering the pipe with Fred, and Bo takes over.", or
/// with no one to take over, that Fred's messages wait.
String _handoverLine(String agent, Pipe pipe, String next) {
  final stops =
      '${nameInText(agent)} stops answering the pipe with ${pipePeerName(pipe)}';
  return next.isEmpty
      ? "$stops. ${pipePeerName(pipe, start: true)}'s messages wait for you "
            'until you choose who answers.'
      : '$stops, and ${nameInText(next)} takes over.';
}

String _and(List<String> names) => names.length < 2
    ? names.join()
    : '${names.take(names.length - 1).join(', ')} and ${names.last}';

/// A pin under Rivet being dragged: it reorders among the pins only, so
/// rows elsewhere don't take it, and dropped anywhere else it goes back.
@immutable
class _PinDrag {
  const _PinDrag(this.agentId);

  final String agentId;
}

/// Whether the drag going on started with a finger (or a pen): its slots
/// tick as they change.
var _touchDrag = false;

/// What dropping [dragged] in the top group does: "Pins June here", or
/// nothing to say when it only moves its pin.
String? _sayPin(Workspace workspace, Agent dragged) =>
    pinnedIds(workspace).contains(dragged.id)
    ? null
    : 'Pins ${dragged.name} here';

/// The pin [dragged] goes before when dropped in a gap above the pins:
/// the first other pin, or "" (last) when there's none.
String _firstPin(Workspace workspace, Agent dragged) =>
    pinnedAgents(workspace)
        .map((agent) => agent.id)
        .firstWhere((id) => id != dragged.id, orElse: () => '');

/// An agent row's menu: Pin or Unpin (on a pin also Move up and Move
/// down), then Agent settings…. With a pointer, a menu at [at]; by touch,
/// the actions sheet (a popover on an iPad's wide window), titled with the
/// agent, its role and project, since it shows twice when pinned.
Future<void> _agentMenu(
  BuildContext context,
  Agent agent, {
  required bool pinRow,
  Offset? at,
}) async {
  final workspace = AppScope.of(context).workspace.workspace;
  final pin = pinLabel(workspace, agent);
  final up = pinRow ? movePin(context, agent, -1) : null;
  final down = pinRow ? movePin(context, agent, 1) : null;
  // Taken now, as up and down: the agent deleted while the menu is open
  // takes its row with it, and Pin still says why it can't.
  final toggle = togglePinLater(context, agent);
  final items = <PointerMenuItem<String>?>[
    if (pin != null)
      PointerMenuItem(
        pin,
        'pin',
        glyph: (color) => ExtensionGlyph(
          icon: pin == 'Pin' ? 'pin' : 'pin-off',
          name: '',
          color: color,
        ),
      ),
    if (up != null)
      PointerMenuItem(
        'Move up',
        'up',
        glyph: (color) =>
            ExtensionGlyph(icon: 'chevron-up', name: '', color: color),
      ),
    if (down != null)
      PointerMenuItem(
        'Move down',
        'down',
        glyph: (color) =>
            ExtensionGlyph(icon: 'chevron-down', name: '', color: color),
      ),
    if (pin != null) null,
    PointerMenuItem(
      'Agent settings…',
      'settings',
      glyph: (color) => CogGlyph(color: color),
    ),
  ];
  final project = projectById(workspace, agent.projectId)?.name ?? '';
  final title = at != null
      ? [agent.name, agent.role, project].where((s) => s.isNotEmpty).join(' · ')
      : _menuTitle(context, agent.name, agent.role, project);
  final chosen = at != null
      ? await showPointerMenu<String>(
          context,
          at: at,
          items: items,
          label: title,
        )
      : await showActions<String>(
          context,
          title: title,
          actions: sheetActionsOf(items),
          // On an iPad's wide window, a popover to the row's right.
          beside: true,
        );
  if (chosen == null) return;
  switch (chosen) {
    case 'pin':
      await toggle();
    case 'up':
      up?.call();
    case 'down':
      down?.call();
    case 'settings' when context.mounted:
      final now = AppScope.of(context).workspace.agent(agent.id) ?? agent;
      await showModal(
        context,
        (context, close) => AgentSettingsForm(agent: now, close: close),
      );
  }
}

/// The touch menu's caption: "Bruno · Project Manager · Claktory" in at
/// most two lines. The name stays whole; past two lines the
/// role goes first, then the project.
String _menuTitle(
  BuildContext context,
  String name,
  String role,
  String project,
) {
  // As the sheet draws it: its own type, never the drawer's denser one
  // (measured at 13pt, drawn at 15pt, it took three lines at the
  // largest text).
  final style = (touchFirst(context) ? PhoneType.secondary : TextStyles.body)
      .copyWith(fontWeight: FontWeight.w600);
  // The sheet's text runs the window's width less its margins; a popover
  // is narrower.
  final width = math.min(MediaQuery.sizeOf(context).width, 420.0) - 64;
  final candidates = [
    [name, role, project],
    [name, project],
    [name],
  ];
  for (final parts in candidates) {
    final title = parts.where((part) => part.isNotEmpty).join(' · ');
    final painter = TextPainter(
      text: TextSpan(text: title, style: style),
      textDirection: TextDirection.ltr,
      textScaler: MediaQuery.textScalerOf(context),
    )..layout(maxWidth: math.max(1, width));
    final lines = painter.computeLineMetrics().length;
    painter.dispose();
    if (lines <= 2) return title;
  }
  return name;
}

/// The tree's row of each agent shown there (not its pin), while built.
final _treeRows = <String, _AgentRowState>{};

/// The agent whose tree row [revealInTree] is bringing into view: the
/// sidebar's lists build all their rows meanwhile, so it's there to scroll
/// to, however far down.
final _revealing = ValueNotifier<String?>(null);

/// How long [revealInTree] waits for the row to show (its project opening
/// first): past that, nothing scrolls.
const _revealFor = Duration(seconds: 3);

/// How long the row's place must hold still before [revealInTree] scrolls
/// to it.
const _revealSettled = Duration(milliseconds: 100);

/// Brings [agent]'s row in the sidebar's tree into view, its project, the
/// Projects section and the agents it's under opened if folded, scrolled
/// to smoothly (at once with Reduce Motion), and points at it once with
/// the usual glow: a pin's double click, so it shows among its neighbours.
void revealInTree(BuildContext context, Agent agent) {
  final backend = AppScope.of(context);
  final workspace = backend.workspace.workspace;
  final still = MediaQuery.disableAnimationsOf(context);
  if (workspace.projectsCollapsed) {
    fireAndLog(
      backend.updateSettings(UpdateSettings(projectsCollapsed: false)),
    );
  }
  final project = projectById(workspace, agent.projectId);
  if (project != null && project.collapsed) {
    fireAndLog(backend.setProjectCollapsed(project.id, false));
  }
  final group = project == null ? null : projectGroupOf(workspace, project);
  if (group != null && group.collapsed) {
    fireAndLog(backend.setProjectGroupCollapsed(group.id, false));
  }
  final byId = {for (final other in workspace.agents) other.id: other};
  final seen = <String>{};
  for (
    var lead = byId[agent.parentId];
    lead != null && seen.add(lead.id);
    lead = byId[lead.parentId]
  ) {
    if (lead.collapsed) fireAndLog(backend.setAgentCollapsed(lead.id, false));
  }
  // Opened as the Claktory has it: each opening comes back in a Workspace
  // of its own, the lead's maybe after the project's has finished growing.
  bool opened() {
    final now = backend.workspace.workspace;
    if (now.projectsCollapsed) return false;
    if (projectById(now, agent.projectId)?.collapsed ?? false) return false;
    final byId = {for (final other in now.agents) other.id: other};
    final seen = <String>{};
    for (
      var lead = byId[agent.parentId];
      lead != null && seen.add(lead.id);
      lead = byId[lead.parentId]
    ) {
      if (lead.collapsed) return false;
    }
    return true;
  }

  _revealing.value = agent.id;
  final until = clock.now().add(_revealFor);
  ({double top, double length})? laidOut;
  Duration? since;
  void look(Duration _) {
    if (_revealing.value != agent.id) return;
    final row = _treeRows[agent.id];
    if (row != null && row.mounted && opened()) {
      // Once a project and a lead opening above it have finished growing
      // (one inside the other, the outer chases the inner, so longer than
      // either): where it lies and the list's length the same for
      // [_revealSettled], longer than the frames an opening takes to start
      // moving. Every row stays built meanwhile: the list's length is only
      // guessed past the rows it has built.
      final now = row.layoutInList();
      final at = SchedulerBinding.instance.currentFrameTimeStamp;
      if (now == null || now != laidOut) {
        laidOut = now;
        since = at;
      } else if (at - since! >= _revealSettled) {
        unawaited(() async {
          await row.reveal(still: still);
          if (_revealing.value == agent.id) _revealing.value = null;
        }());
        return;
      }
    } else {
      laidOut = null;
    }
    if (clock.now().isAfter(until)) {
      _revealing.value = null;
      return;
    }
    WidgetsBinding.instance.addPostFrameCallback(look);
    WidgetsBinding.instance.scheduleFrame();
  }

  WidgetsBinding.instance.addPostFrameCallback(look);
  WidgetsBinding.instance.scheduleFrame();
}

/// The agents pinned under Rivet, from any project, in the person's order:
/// each the agent row people know, its role
/// and project on its second line, with no disclosure and no reports
/// under it. They drag among themselves to reorder.
class _Pins extends StatelessWidget {
  const _Pins({
    required this.pins,
    required this.selectedAgentId,
    required this.gutter,
  });

  final List<Agent> pins;
  final String selectedAgentId;

  /// Room for a disclosure, as the agents above have.
  final bool gutter;

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    final workspace = backend.workspace.workspace;
    final order = [for (final pin in pins) pin.id];
    // In line with the rows above, inside their place's 1px edge.
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 1),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final pin in pins)
            Kept(
              key: ValueKey('pin/${pin.id}'),
              inputs: [
                pin,
                projectById(workspace, pin.projectId)?.name,
                backend.workspace.agent(pin.leadId),
                selectedAgentId,
                order,
                gutter,
              ],
              builder: (_) => _AgentRow(
                agent: pin,
                projectId: pin.projectId,
                selected: pin.id == selectedAgentId,
                onTap: () => _selectAgent(context, pin),
                onReach: () => _selectAgent(context, pin, reach: true),
                onDoubleClick: () => revealInTree(context, pin),
                gutter: gutter,
                children: const [],
                siblings: order,
                pinOrder: order,
              ),
            ),
        ],
      ),
    );
  }
}

/// A pin's name over its role and project ("Product Marketing ·
/// Claktory"): the role cut first, the project kept whole. At the largest
/// text, the role and the project each take a line, the role cut and the
/// project whole.
class _PinName extends StatelessWidget {
  const _PinName({
    required this.name,
    required this.role,
    required this.project,
    required this.style,
    required this.roleColor,
    this.wait = false,
  });

  final String name;
  final String role;
  final String project;
  final TextStyle style;
  final Color roleColor;

  /// [role] is what the agent waits for, wrapped by touch as
  /// [_NameOverRole.wait] is, its project on a line of its own.
  final bool wait;

  @override
  Widget build(BuildContext context) {
    final touch = touchFirst(context);
    final small = touch
        ? TypeScale.of(context).caption.copyWith(height: 1.25, color: roleColor)
        : roleStyle(roleColor);
    Text line(String text) => Text(
      text,
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      softWrap: false,
      style: small,
    );
    final Widget second;
    if (wait && touch) {
      second = Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(role, style: small),
          if (project.isNotEmpty) line(project),
        ],
      );
    } else if (role.isEmpty || project.isEmpty) {
      second = line(role.isEmpty ? project : role);
    } else if (largeText(context)) {
      second = Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [line(role), line(project)],
      );
    } else {
      second = LayoutBuilder(
        builder: (context, box) {
          final painter = TextPainter(
            text: TextSpan(text: ' · $project', style: small),
            textDirection: TextDirection.ltr,
            textScaler: MediaQuery.textScalerOf(context),
            maxLines: 1,
          )..layout();
          final tail = painter.width;
          painter.dispose();
          // No room even for the project: it alone, cut at its end.
          if (tail >= box.maxWidth) return line(project);
          return Row(
            children: [
              Flexible(child: line(role)),
              Text(' · $project', maxLines: 1, softWrap: false, style: small),
            ],
          );
        },
      );
    }
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          name,
          maxLines: largeText(context) ? null : 1,
          overflow: largeText(context) ? null : TextOverflow.ellipsis,
          style: style.copyWith(height: 1.25),
        ),
        second,
      ],
    );
  }
}

/// Sends [arrange], asking first when it takes [dragged] into another
/// project or out of any; then the moved row offers Undo for
/// [sidebarMoveTime]. A refusal (a lead the backend won't take) says why.
void _arrangeOrSay(BuildContext context, Agent dragged, ArrangeAgent arrange) {
  final backend = AppScope.of(context);
  final workspace = backend.workspace.workspace;
  final says = _saysMoved(workspace, dragged, arrange);
  final view = View.maybeOf(context);
  void refused(Object error) {
    if (!context.mounted || error is! RequestFailure) return;
    unawaited(
      showModal(
        context,
        (context, close) => _Refused(
          title: "Couldn't move ${dragged.name}",
          why: error.message,
          close: close,
        ),
      ),
    );
  }

  fireAndLog(() async {
    try {
      if (_across(dragged, arrange)) {
        final preview = await backend.previewArrange(arrange);
        if (!context.mounted) return;
        final effects = moveEffects(
          backend.workspace.workspace,
          dragged,
          arrange,
          preview,
        );
        var move = false;
        await showModal(
          context,
          (context, close) => FormFrame(
            title: effects.title,
            points: effects.points,
            fields: const [],
            error: null,
            submitLabel: 'Move',
            onSubmit: () {
              move = true;
              close();
            },
            onCancel: close,
          ),
        );
        if (!move) return;
      }
      final arranged = await backend.arrangeAgent(arrange);
      unawaited(Haptics.success());
      _openWhereItWent(backend, dragged, arrange);
      if (arranged == null || says == null) return;
      _move.value = SidebarMove(
        backend: backend,
        agentId: dragged.id,
        name: dragged.name,
        says: says,
        token: arranged.token,
        until: DateTime.now().add(sidebarMoveTime),
      );
      if (view != null) {
        unawaited(
          SemanticsService.sendAnnouncement(
            view,
            '${dragged.name}: $says',
            TextDirection.ltr,
          ),
        );
      }
    } on RequestFailure catch (error) {
      refused(error);
    }
  }());
}

/// Opens the collapsed project or agent [dragged] was dropped into, so its
/// row, and the Undo on it, can be seen.
void _openWhereItWent(Backend backend, Agent dragged, ArrangeAgent arrange) {
  final workspace = backend.workspace.workspace;
  final to = arrange.hasProjectId() ? arrange.projectId : dragged.projectId;
  final project = workspace.projects.where((p) => p.id == to).firstOrNull;
  if (project != null && project.collapsed) {
    fireAndLog(backend.setProjectCollapsed(project.id, false));
  }
  final lead = workspace.agents
      .where((a) => a.id == arrange.parentId)
      .firstOrNull;
  if (lead != null && lead.collapsed) {
    fireAndLog(backend.setAgentCollapsed(lead.id, false));
  }
}

/// How much a glyph of [size] grows with the text by touch, as SF Symbols
/// do, to twice its size at most; a pointer's sidebar keeps its sizes.
double _growth(BuildContext context, double size) =>
    touchFirst(context) ? glyphGrowth(context, size: size) : 1;

/// [glyph], [size] points, grown by [_growth].
Widget _grown(BuildContext context, Widget glyph, {required double size}) =>
    touchFirst(context) ? glyphWithText(context, glyph, size: size) : glyph;

/// [glyph], [size] points, grown [by] times.
Widget _grownBy(Widget glyph, {required double size, required double by}) =>
    by == 1
    ? glyph
    : SizedBox.square(
        dimension: size * by,
        child: FittedBox(child: glyph),
      );

/// How much the footer's Settings and More glyphs grow in [width]: with
/// the text ([_growth]), as far as the room beside the longer label leaves,
/// since the words keep their size first.
double _footerGrowth(BuildContext context, double width) {
  final painter = TextPainter(
    text: TextSpan(text: 'Settings', style: TypeScale.of(context).body),
    textDirection: Directionality.of(context),
    textScaler: MediaQuery.textScalerOf(context),
  )..layout();
  final words = painter.width;
  painter.dispose();
  final room = width - Space.s * 2 - (Space.xs + 2) - words;
  return (room / 16).clamp(1.0, _growth(context, 16));
}

/// A disclosure's size before [_growth]: from the accessibility text sizes
/// up larger, so its thin mark still reads as a chevron beside the names.
double _chevronSize(BuildContext context) => largeText(context) ? 14 : 10;

/// A row's disclosure chevron, pointing right (or [down]), grown with the
/// text by touch.
Widget _disclosure(BuildContext context, Color color, {bool down = false}) {
  final size = _chevronSize(context);
  return _grown(
    context,
    SizedBox.square(
      dimension: size,
      child: FittedBox(
        child: Chevron(color: color, down: down),
      ),
    ),
    size: size,
  );
}

/// The room a row gives its leading [_disclosure], with the gap after it:
/// [small] below the accessibility text sizes; from them up a little more,
/// the chevron filling it, the name keeping its width.
double _disclosureWidth(BuildContext context, {required double small}) =>
    largeText(context) ? Space.m + 2 + 10 : small;

/// A row's "something new" dot, grown with the text by touch.
double _dotSize(BuildContext context) => 7 * _growth(context, 7);

/// A project's or a group's row: [before] its name, the name, [badges]
/// (its count, what waits), then [after] (its controls). From the
/// accessibility text sizes up the name wraps to two lines rather than
/// being cut short, since names in a group often start alike; the badges
/// go under it, as an agent's role does, leaving it the width up to the
/// controls; and what's beside it lines up with its first line. A word too
/// wide for even that is cut at the end of the line rather than broken.
/// [quiet]: the row's own label says the name.
class _NameRow extends StatelessWidget {
  const _NameRow({
    required this.name,
    required this.style,
    required this.before,
    required this.badges,
    required this.after,
    this.quiet = false,
  });

  final String name;
  final TextStyle style;
  final List<Widget> before;
  final List<Widget> badges;
  final List<Widget> after;
  final bool quiet;

  Widget _text(int lines) {
    final text = Text(
      name,
      maxLines: lines,
      overflow: TextOverflow.ellipsis,
      style: style,
    );
    return quiet ? ExcludeSemantics(child: text) : text;
  }

  /// Whether one of the name's words is wider than [width].
  bool _wordTooWide(BuildContext context, double width) {
    final painter = TextPainter(
      textDirection: Directionality.of(context),
      textScaler: MediaQuery.textScalerOf(context),
    );
    try {
      for (final word in name.split(RegExp(r'\s+'))) {
        painter
          ..text = TextSpan(text: word, style: style)
          ..layout();
        if (painter.width > width) return true;
      }
      return false;
    } finally {
      painter.dispose();
    }
  }

  @override
  Widget build(BuildContext context) {
    if (!largeText(context)) {
      return Row(
        children: [
          ...before,
          Expanded(child: _text(1)),
          ...badges,
          ...after,
        ],
      );
    }
    final line =
        MediaQuery.textScalerOf(context).scale(style.fontSize ?? 13) *
        (style.height ?? 1.2);
    // A finger's controls beside it are a target tall.
    final band = math.max(line, touchFirst(context) ? Touch.target : 0.0);
    Widget onFirstLine(Widget child) => SizedBox(
      height: band,
      child: Center(child: child),
    );
    final rtl = Directionality.of(context) == TextDirection.rtl;
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        for (final child in before) onFirstLine(child),
        Expanded(
          child: Padding(
            padding: EdgeInsets.only(top: (band - line) / 2),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                LayoutBuilder(
                  builder: (context, box) =>
                      _text(_wordTooWide(context, box.maxWidth) ? 1 : 2),
                ),
                if (badges.isNotEmpty)
                  // At the name's edge: each badge keeps the gap it has
                  // after a name beside it.
                  Transform.translate(
                    offset: Offset(rtl ? Space.s : -Space.s, 0),
                    child: Padding(
                      padding: const EdgeInsets.only(bottom: Space.xs),
                      child: Row(children: badges),
                    ),
                  ),
              ],
            ),
          ),
        ),
        for (final child in after) onFirstLine(child),
      ],
    );
  }
}

/// A drop the backend refused: what didn't happen, why, and OK.
class _Refused extends StatelessWidget {
  const _Refused({required this.title, required this.why, required this.close});

  final String title;
  final String why;
  final VoidCallback close;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(title, style: type.emphasis.copyWith(color: palette.text)),
        const SizedBox(height: Space.s),
        Text(why, style: type.body.copyWith(color: palette.textMuted)),
        const SizedBox(height: Space.l),
        Align(
          alignment: Alignment.centerRight,
          child: Button(label: 'OK', primary: true, onPressed: close),
        ),
      ],
    );
  }
}

/// A pipe to another Claktory, under its project's agents: a portal in the
/// pipe's color where an agent's character would be, its name over where it
/// stands, and like an agent's row, a needs-you count for what waits for
/// the person (held messages, its approval, a loop's Continue) or a dot for
/// something new. A click opens it; a right click, or a touch and hold,
/// offers to move it to a group. With a pointer it drags onto a group's
/// row.
class _PipeRow extends StatelessWidget {
  const _PipeRow({
    super.key,
    required this.pipe,
    required this.selected,
    required this.onTap,
  });

  final Pipe pipe;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final workspace = AppScope.of(context).workspace.workspace;
    // Its liaison, bound to it: no row of its own, its face at this row's
    // end, its work as this row's wave and its waiting in this row's count.
    final liaison = pipeLiaison(workspace, pipe);
    final waiting = pipeWaitingAll(workspace, pipe);
    final unseen = pipe.unseen || (liaison?.unseen ?? false);
    final stands = unseen || waiting > 0;
    final closed = pipe.state == PipeState.PIPE_STATE_CLOSED;
    final phone = touchFirst(context);
    final row = Semantics(
      label: liaison == null ? 'Pipe' : 'Pipe, liaison ${liaison.name}',
      child: _Row(
        key: ValueKey('pipe-row/${pipe.id}'),
        height: 40,
        selected: selected,
        onTap: onTap,
        onSecondaryTap: () => unawaited(pipeGroupActions(context, pipe)),
        underlay: liaison != null && atWork(liaison)
            ? WorkingWave(
                color: agentColor(liaison.color),
                radius: Radii.control - 1,
              )
            : null,
        builder: (context, hovered) => Row(
          children: [
            Padding(
              padding: const EdgeInsets.only(right: Space.s - 2),
              child: SizedBox.square(
                dimension: touchFirst(context) ? _phoneAvatar(context) : 24,
                child: Center(
                  child: PortalGlyph(
                    color: closed ? palette.textFaint : pipeColor,
                  ),
                ),
              ),
            ),
            Expanded(
              child: _NameOverRole(
                name: pipe.name,
                role: pipeStatus(pipe, lead: pipeLead(workspace, pipe)),
                style: TypeScale.of(context).body.copyWith(
                  color: selected || hovered || stands
                      ? palette.text
                      : palette.textMuted,
                  fontWeight: stands
                      ? FontWeight.w600
                      : selected
                      ? FontWeight.w500
                      : FontWeight.w400,
                ),
                roleColor: selected || hovered
                    ? palette.textMuted
                    : palette.textFaint,
              ),
            ),
            if (liaison != null)
              Padding(
                padding: const EdgeInsets.only(left: Space.s),
                child: ExcludeSemantics(
                  child: AgentCharacter(
                    agent: identityOf(liaison),
                    size: phone ? 28 : 20,
                  ),
                ),
              ),
            if (waiting > 0)
              _needsYou(waitingLabel(pipe.name, waiting), waiting)
            else if (unseen)
              Padding(
                padding: const EdgeInsets.only(left: Space.s, right: Space.xs),
                child: Semantics(
                  label: '${pipe.name} has something new',
                  child: Dot(color: pipeColor, size: _dotSize(context)),
                ),
              ),
          ],
        ),
      ),
    );
    // A finger's touch and hold is the menu (Move to group…), so only a
    // pointer drags it.
    return _PointerDraggable<_PipeDrag>(
      data: _PipeDrag(pipe.id),
      dragAnchorStrategy: pointerDragAnchorStrategy,
      feedback: _DragFeedback(name: pipe.name, palette: palette),
      childWhenDragging: Opacity(opacity: 0.4, child: row),
      child: row,
    );
  }
}

/// A pipe being dragged onto a group's row.
@immutable
class _PipeDrag {
  const _PipeDrag(this.pipeId);

  final String pipeId;
}

/// A project's pipe group: a row with the group's glyph, its name,
/// how many pipes it holds and a disclosure, its pipes under it. A tap
/// folds it away or opens it (the same on every device); a right click or
/// a touch and hold offers Rename… and Delete group…; a pipe dropped on it
/// moves in. Folded, it speaks for its pipes: the wave while a liaison
/// works, and what's new or waits.
class _PipeGroupRow extends StatelessWidget {
  const _PipeGroupRow({
    super.key,
    required this.group,
    required this.pipes,
    required this.selectedPipeId,
  });

  final PipeGroup group;
  final List<Pipe> pipes;
  final String selectedPipeId;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final workspace = backend.workspace.workspace;
    final folded = group.collapsed;
    final hidden = folded ? pipes : const <Pipe>[];
    final working = hidden.any((pipe) {
      final liaison = pipeLiaison(workspace, pipe);
      return liaison != null && atWork(liaison);
    });
    final waiting = hidden.fold(
      0,
      (sum, pipe) => sum + pipeWaitingAll(workspace, pipe),
    );
    final unseen = hidden.any(
      (pipe) => pipe.unseen || (pipeLiaison(workspace, pipe)?.unseen ?? false),
    );
    final stands = unseen || waiting > 0;
    final phone = touchFirst(context);
    final heading = Semantics(
      button: true,
      label: pipeGroupLabel(group, pipes.length, unseen: unseen),
      child: _Row(
        key: ValueKey('pipe-group/${group.id}'),
        underlay: working
            ? WorkingWave(color: pipeColor, radius: Radii.control - 1)
            : null,
        onTap: () => fireAndLog(
          backend.setPipeGroupCollapsed(group.id, !group.collapsed),
        ),
        onSecondaryTap: () => unawaited(pipeGroupMenu(context, group)),
        builder: (context, hovered) {
          final quiet = hovered ? palette.textMuted : palette.textFaint;
          return Row(
            children: [
              Padding(
                padding: const EdgeInsets.only(right: Space.s - 2),
                child: SizedBox(
                  width: phone ? _phoneAvatar(context) : 24,
                  child: const Center(child: PipeGroupGlyph()),
                ),
              ),
              Expanded(
                child: ExcludeSemantics(
                  child: Text(
                    group.name,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TypeScale.of(context).body.copyWith(
                      color: hovered || stands
                          ? palette.text
                          : palette.textMuted,
                      fontWeight: stands ? FontWeight.w600 : FontWeight.w500,
                    ),
                  ),
                ),
              ),
              Padding(
                padding: const EdgeInsets.only(left: Space.s),
                child: ExcludeSemantics(
                  child: Text(
                    '${pipes.length}',
                    style: TypeScale.of(context).caption.copyWith(color: quiet),
                  ),
                ),
              ),
              if (waiting > 0)
                _needsYou(waitingLabel(group.name, waiting), waiting)
              else if (unseen)
                Padding(
                  padding: const EdgeInsets.only(left: Space.s),
                  child: Dot(color: pipeColor, size: _dotSize(context)),
                ),
              SizedBox(
                width: phone ? Touch.target - Space.s : Space.l,
                child: Align(
                  alignment: phone ? Alignment.center : Alignment.centerRight,
                  child: AnimatedRotation(
                    turns: folded ? 0 : 0.25,
                    duration: Motion.fast,
                    curve: Curves.easeOut,
                    child: _disclosure(context, quiet),
                  ),
                ),
              ),
            ],
          );
        },
      ),
    );
    final target = DragTarget<_PipeDrag>(
      onWillAcceptWithDetails: (details) {
        final pipe = _pipe(workspace, details.data.pipeId);
        return pipe != null &&
            pipe.projectId == group.projectId &&
            pipe.groupId != group.id;
      },
      onAcceptWithDetails: (details) {
        final pipe = _pipe(workspace, details.data.pipeId);
        if (pipe != null) dropPipeOnGroup(context, pipe, group);
      },
      builder: (context, candidates, _) => AnimatedContainer(
        duration: Motion.fast,
        curve: Curves.easeOut,
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(Radii.control),
          border: Border.all(
            color: candidates.isEmpty
                ? const Color(0x00000000)
                : palette.signal,
          ),
        ),
        child: heading,
      ),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        target,
        AnimatedSize(
          duration: Motion.base,
          curve: Curves.easeOut,
          alignment: Alignment.topCenter,
          child: folded
              ? const SizedBox(width: double.infinity)
              : Padding(
                  padding: EdgeInsets.only(
                    left: isPhoneLayout(context) ? Space.s : Space.m + 2,
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      for (final pipe in pipes)
                        _PipeRow(
                          key: ValueKey('pipe-slot/${pipe.id}'),
                          pipe: pipe,
                          selected: pipe.id == selectedPipeId,
                          onTap: () => _selectPipe(context, pipe),
                        ),
                      if (pipes.isEmpty)
                        Padding(
                          padding: const EdgeInsets.symmetric(
                            horizontal: Space.s,
                            vertical: Space.xs,
                          ),
                          child: Text(
                            'No pipes',
                            style: TypeScale.of(context).caption
                                .copyWith(color: palette.textFaint),
                          ),
                        ),
                    ],
                  ),
                ),
        ),
      ],
    );
  }

  static Pipe? _pipe(Workspace workspace, String id) {
    for (final pipe in workspace.pipes) {
      if (pipe.id == id) return pipe;
    }
    return null;
  }
}

/// "Needs you" at the top of the sidebar while anything, anywhere, waits
/// for the person's answer: the inbox glyph, the words, and the count in
/// the needs-you pill. A click opens focus mode on a computer and a wide
/// iPad; in a phone's drawer a tap pushes the page,
/// the row in the drawer's sizes as its footer's places.
class _NeedsYouRow extends StatelessWidget {
  const _NeedsYouRow({required this.count, required this.quiet});

  final int count;

  /// No item waits either, so with no [count] it opens on History.
  final bool quiet;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final phone = isPhoneLayout(context);
    return _Row(
      key: const ValueKey('needs-you'),
      // On a phone a full row, a finger's height, as an agent's.
      height: phone ? 40 : 28,
      selected: !phone && AppScope.pageShown(context, AppPage.inbox),
      // On a computer and a wide iPad, focus mode at once, full window; a
      // narrow window, the page. With nothing waiting, History.
      onTap: count == 0 && quiet
          ? !phone && AppScope.pageShown(context, AppPage.inbox)
                ? () => AppScope.togglePage(context, AppPage.inbox)
                : () => openNeedsYouHistory(context)
          : phone
          ? () => AppScope.openPage(context, AppPage.inbox)
          : needsYouIsFocusMode(context)
          ? () => openFocusMode(context)
          : () => AppScope.togglePage(context, AppPage.inbox),
      // The words never cut: the glyph grows with the text only as far as
      // they still fit beside the badge, and from the accessibility sizes
      // up they wrap, the glyph and badge by their first line.
      builder: (context, hovered) {
        final style = (phone ? TypeScale.of(context).body : TextStyles.body)
            .copyWith(color: palette.text, fontWeight: FontWeight.w600);
        final large = largeText(context);
        final line =
            MediaQuery.textScalerOf(context).scale(style.fontSize ?? 13) *
            (style.height ?? 1.2);
        Widget onFirstLine(Widget child) => large
            ? SizedBox(
                height: line,
                child: Center(child: child),
              )
            : child;
        final base = phone ? 18.0 : 14.0;
        final column = phone ? 32.0 : Space.l + 2;
        return Row(
          crossAxisAlignment: large
              ? CrossAxisAlignment.start
              : CrossAxisAlignment.center,
          children: [
            Expanded(
              child: LayoutBuilder(
                builder: (context, box) {
                  final painter = TextPainter(
                    text: TextSpan(text: 'Needs you', style: style),
                    textDirection: Directionality.of(context),
                    textScaler: MediaQuery.textScalerOf(context),
                  )..layout();
                  final words = painter.width;
                  painter.dispose();
                  final grow = (1 + (box.maxWidth - words - column) / base)
                      .clamp(1.0, _growth(context, base));
                  return Row(
                    crossAxisAlignment: large
                        ? CrossAxisAlignment.start
                        : CrossAxisAlignment.center,
                    children: [
                      onFirstLine(
                        SizedBox(
                          width: column + base * (grow - 1),
                          child: Align(
                            alignment: AlignmentDirectional.centerStart,
                            child: _grownBy(
                              ExtensionGlyph(
                                icon: 'inbox',
                                name: 'Needs you',
                                color: palette.text,
                                size: base,
                              ),
                              size: base,
                              by: grow,
                            ),
                          ),
                        ),
                      ),
                      Expanded(
                        child: Text(
                          'Needs you',
                          maxLines: phone || large ? 2 : 1,
                          overflow: TextOverflow.ellipsis,
                          style: style,
                        ),
                      ),
                    ],
                  );
                },
              ),
            ),
            if (count > 0) onFirstLine(_needsYou(needsYouLabel(count), count)),
          ],
        );
      },
    );
  }
}

class _QuietRow extends StatelessWidget {
  const _QuietRow({
    required this.label,
    required this.onTap,
    this.waiting = 0,
    this.waitingLabel =
        'Something in another project is waiting for your answer',
  });

  final String label;
  final VoidCallback onTap;

  /// What waits for the person out of sight behind it: marked at its end.
  final int waiting;

  /// What the mark says to VoiceOver.
  final String waitingLabel;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return _Row(
      onTap: onTap,
      builder: (context, hovered) => Row(
        children: [
          Expanded(
            child: Text(
              label,
              style: TypeScale.of(context).body.copyWith(
                color: hovered ? palette.textMuted : palette.textFaint,
              ),
            ),
          ),
          if (waiting > 0) _needsYou(waitingLabel, waiting),
        ],
      ),
    );
  }
}

/// How many chats the sidebar lists, the newest; "Show all" opens the rest.
const chatsListed = 20;

/// The person's chats: conversations of their own beside the agents,
/// for a question that isn't any agent's job. Under "Chats" (its "+" starts
/// a new one), the [chatsListed] newest, each a row with a speech bubble
/// and its title, no character and no color, since a chat is a session,
/// not someone; then "Show all" when there are more. With none yet, one
/// quiet "New chat" row.
class _Chats extends StatelessWidget {
  const _Chats({required this.chats, required this.selectedId});

  /// Newest first.
  final List<Chat> chats;
  final String selectedId;

  /// Opens a new chat (on a phone, in front).
  static void startNew(BuildContext context) {
    startNewChat(context);
    _toConversation(context);
  }

  void _new(BuildContext context) => startNew(context);

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final listed = chats.take(chatsListed).toList();
    final rest = chats.skip(chatsListed).toList();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (chats.isEmpty)
          _Row(
            onTap: () => _new(context),
            builder: (context, hovered) => Row(
              children: [
                _ChatMark(
                  color: hovered ? palette.textMuted : palette.textFaint,
                ),
                Expanded(
                  child: Text(
                    'New chat',
                    style: TypeScale.of(context).body.copyWith(
                      color: hovered ? palette.textMuted : palette.textFaint,
                    ),
                  ),
                ),
              ],
            ),
          ),
        for (final chat in listed)
          _ChatRow(
            key: ValueKey('chat-row/${chat.id}'),
            chat: chat,
            selected: chat.id == selectedId,
          ),
        if (rest.isNotEmpty)
          _QuietRow(
            // One word for it in the drawer, as Needs you's See all.
            label: isPhoneLayout(context) ? 'See all' : 'Show all',
            waiting: rest.fold<int>(0, (sum, chat) => sum + chatWaiting(chat)),
            waitingLabel: 'A chat not shown here is waiting for your answer',
            onTap: () => _showAll(context),
          ),
      ],
    );
  }

  /// Every chat: on a phone a page of its own over the conversation, on a
  /// Mac a dialog.
  void _showAll(BuildContext context) {
    final routes = PhoneRoutes.of(context);
    if (routes != null) {
      routes.closeDrawer();
      unawaited(
        routes.push<void>(
          PhoneRoute(id: 'chats', builder: (context) => const _ChatsPage()),
        ),
      );
      return;
    }
    showModal(
      context,
      (context, close) => SizedBox(
        width: 440,
        height: 520,
        child: ChatHistory(
          onOpen: (chat) {
            close();
            openChat(context, chat);
          },
        ),
      ),
    );
  }
}

/// On a phone, every chat as a page (Back, "Chats", New chat): a tap opens
/// one as the conversation.
class _ChatsPage extends StatelessWidget {
  const _ChatsPage();

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    void back() => PhoneRoutes.of(context)?.pop<void>();
    return ColoredBox(
      color: palette.sidebar,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          PhoneHeader(
            leading: HeaderButton.back(onTap: back),
            title: Text(
              'Chats',
              style: PhoneType.emphasis.copyWith(color: palette.text),
            ),
            trailing: [
              HeaderButton(
                label: 'New chat',
                onTap: () {
                  startNewChat(context);
                  _toConversation(context);
                },
                glyph: (color) =>
                    ExtensionGlyph(icon: 'plus', name: '+', color: color),
              ),
            ],
          ),
          Expanded(
            child: ChatHistory(
              onOpen: (chat) {
                openChat(context, chat);
                _toConversation(context);
              },
            ),
          ),
        ],
      ),
    );
  }
}

/// A chat's mark where an agent's character would be: a speech bubble,
/// in the row's quiet color.
class _ChatMark extends StatelessWidget {
  const _ChatMark({required this.color});

  final Color color;

  @override
  Widget build(BuildContext context) {
    final phone = touchFirst(context);
    return Padding(
      padding: const EdgeInsets.only(right: Space.s - 2),
      child: SizedBox.square(
        dimension: phone ? _phoneAvatar(context) : 24,
        child: Center(
          child: _grown(context, ChatGlyph(color: color), size: 16),
        ),
      ),
    );
  }
}

/// One chat: its bubble and title (bold while something new or waiting
/// is in it), a faint wave across it while it replies, then the
/// needs-you count of a proposal waiting, or a dot for a reply not yet
/// read. A tap opens it; a right click, or a touch and hold, offers Rename
/// and Delete.
class _ChatRow extends StatelessWidget {
  const _ChatRow({super.key, required this.chat, required this.selected});

  final Chat chat;
  final bool selected;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final title = chatTitle(chat);
    final waiting = chatWaiting(chat);
    final stands = chat.unseen || waiting > 0;
    // Held up by usage limits: under its title, what it waits for, as an
    // agent's row says it in its role's place.
    final wait = chatUsageWaitLine(chat);
    return Semantics(
      label: 'Chat',
      child: _Row(
        // Taller with the wait, for its line under the title.
        height: wait.isEmpty ? 28 : 40,
        selected: selected,
        onTap: () {
          openChat(context, chat);
          _toConversation(context);
        },
        // As its own "…": Rename…, Change model… and Delete….
        onSecondaryTap: () => chatActions(context, chat, search: false),
        // While it replies (not while it waits); in no one's color, as a
        // chat is no one.
        underlay: chatAtWork(chat)
            ? WorkingWave(color: palette.textFaint, radius: Radii.control - 1)
            : null,
        builder: (context, hovered) => Row(
          children: [
            _ChatMark(
              color: selected || hovered
                  ? palette.textMuted
                  : palette.textFaint,
            ),
            Expanded(
              child: _NameOverRole(
                name: title,
                role: wait,
                style: TypeScale.of(context).body.copyWith(
                  color: selected || hovered || stands
                      ? palette.text
                      : palette.textMuted,
                  fontWeight: stands
                      ? FontWeight.w600
                      : selected
                      ? FontWeight.w500
                      : FontWeight.w400,
                ),
                roleColor: selected || hovered
                    ? palette.textMuted
                    : palette.textFaint,
              ),
            ),
            // As an agent's row: Try now (or Sign in…) under the pointer.
            if (wait.isNotEmpty && hovered && !touchFirst(context))
              Padding(
                padding: const EdgeInsets.only(left: Space.xs),
                child: TryNow(wait: wait, waiting: chat.id),
              ),
            if (waiting > 0)
              _needsYou(waitingLabel(title, waiting), waiting)
            else if (chat.unseen)
              Padding(
                padding: const EdgeInsets.only(left: Space.s, right: Space.xs),
                child: Semantics(
                  label: '$title has something new',
                  child: Dot(color: palette.textMuted, size: _dotSize(context)),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

/// The needs-you mark at the end of a sidebar row, where the unseen dot
/// would be.
Widget _needsYou(String label, int count) => Padding(
  padding: const EdgeInsets.only(left: Space.s, right: Space.xs),
  child: NeedsYouMark(count: count, label: label),
);

/// Archived projects, at the bottom of the project list: "Archived (N)",
/// which opens in place to list them, each with Unarchive. A click on one
/// opens its settings.
class _Archived extends StatefulWidget {
  const _Archived({required this.projects});

  final List<Project> projects;

  @override
  State<_Archived> createState() => _ArchivedState();
}

class _ArchivedState extends State<_Archived> {
  var _open = false;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Padding(
      padding: const EdgeInsets.only(top: Space.s),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _Row(
            onTap: () => setState(() => _open = !_open),
            builder: (context, hovered) => Row(
              children: [
                Expanded(
                  child: Text(
                    'Archived (${widget.projects.length})',
                    style: TypeScale.of(context).body.copyWith(
                      color: hovered ? palette.textMuted : palette.textFaint,
                    ),
                  ),
                ),
                _disclosure(
                  context,
                  hovered ? palette.textMuted : palette.textFaint,
                  down: _open,
                ),
              ],
            ),
          ),
          if (_open)
            for (final project in widget.projects)
              _Row(
                key: ValueKey('archived:${project.id}'),
                onTap: () => _openProjectSettings(context, project),
                onSecondaryTap: () => _openProjectSettings(context, project),
                builder: (context, hovered) => Row(
                  children: [
                    SizedBox(
                      width: Space.l + 2,
                      child: Align(
                        alignment: Alignment.centerLeft,
                        child: FolderGlyph(color: palette.textFaint),
                      ),
                    ),
                    Expanded(
                      child: Text(
                        project.name,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TypeScale.of(context).body.copyWith(
                          color: hovered
                              ? palette.textMuted
                              : palette.textFaint,
                        ),
                      ),
                    ),
                    _Unarchive(project: project),
                  ],
                ),
              ),
        ],
      ),
    );
  }
}

/// A quiet "Unarchive" at the end of an archived project's row.
class _Unarchive extends StatelessWidget {
  const _Unarchive({required this.project});

  final Project project;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    return Semantics(
      button: true,
      label: 'Unarchive ${project.name}',
      child: Pressable(
        onTap: () => fireAndLog(unarchiveProject(backend, project)),
        builder: (context, hovered) => Padding(
          padding: const EdgeInsets.symmetric(horizontal: Space.xs),
          child: ExcludeSemantics(
            child: Text(
              'Unarchive',
              style: TypeScale.of(context).caption.copyWith(
                color: hovered ? palette.text : palette.textMuted,
                fontWeight: FontWeight.w500,
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// On a phone, the drawer's tree narrowed to [query]: the agents and
/// pipes whose names (or roles, or projects' names) have it in them, each
/// with its project, here on the phone.
class SidebarSearch extends StatelessWidget {
  const SidebarSearch({super.key, required this.query});

  final String query;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.workspace,
      builder: (context, _) {
        final workspace = backend.workspace.workspace;
        final wanted = query.toLowerCase();
        bool has(String text) => text.toLowerCase().contains(wanted);
        String projectName(String id) =>
            id.isEmpty ? '' : projectById(workspace, id)?.name ?? '';
        final found = <Object>[
          for (final agent in workspace.agents)
            if (agent.pipeId.isEmpty &&
                archivedProjectOf(workspace, agent) == null &&
                (has(agent.name) ||
                    has(agent.role) ||
                    has(projectName(agent.projectId))))
              agent,
          // A pipe is found by its liaison's name too.
          for (final pipe in workspace.pipes)
            if (has(pipe.name) ||
                has(projectName(pipe.projectId)) ||
                has(pipeLiaison(workspace, pipe)?.name ?? ''))
              pipe,
          for (final chat in chatsNewestFirst(workspace))
            if (has(chatTitle(chat))) chat,
        ];
        if (found.isEmpty) {
          return Padding(
            padding: const EdgeInsets.all(Space.l),
            child: Text(
              'Nothing matches “$query”.',
              style: TypeScale.of(context).body
                  .copyWith(color: palette.textMuted),
            ),
          );
        }
        return ListView(
          padding: const EdgeInsets.fromLTRB(Space.s, 0, Space.s, Space.m),
          children: [
            for (final item in found)
              if (item is Chat)
                _ChatRow(
                  key: ValueKey('chat-row/${item.id}'),
                  chat: item,
                  selected: false,
                )
              else
                _FlatRow(item: item, project: true),
          ],
        );
      },
    );
  }
}

/// A found agent's or pipe's menu, as its row in the tree has: at a
/// pointer's [at], or by touch as a sheet. Null for what has none.
Future<void> Function(Offset? at)? foundMenu(
  BuildContext context,
  Found found,
) => switch (found.item) {
  final Agent agent => (at) => _agentMenu(
    context,
    agent,
    pinRow: false,
    at: at,
  ),
  final Pipe pipe => (_) => pipeGroupActions(context, pipe),
  _ => null,
};

/// Where [project] lives, for a search's line: its group, then its name
/// ("Clients › Acme"); its name alone outside any group.
String _projectPath(Workspace workspace, Project project) =>
    [?projectGroupOf(workspace, project)?.name, project.name].join(' › ');

/// A project found by a search: the tree back, with it and its group
/// open.
void _showProject(BuildContext context, Project project) {
  final backend = AppScope.of(context);
  final workspace = backend.workspace.workspace;
  final focused = workspace.focusedProjectId;
  if (focused.isNotEmpty && focused != project.id) {
    fireAndLog(backend.focusProject(''));
  }
  _unfold(backend, workspace, project);
}

/// An agent or a pipe on a row of its own, outside the tree (a search):
/// its character or portal, its name over its role or status (and with
/// [project], its project's name), and what waits. A tap opens it; a right
/// click, the menu key or a touch and hold, its menu, as its row in the
/// tree has.
class _FlatRow extends StatefulWidget {
  const _FlatRow({required this.item, this.project = false});

  /// An [Agent] or a [Pipe].
  final Object item;
  final bool project;

  @override
  State<_FlatRow> createState() => _FlatRowState();
}

class _FlatRowState extends State<_FlatRow> {
  Offset? _downAt;
  PointerDeviceKind? _downKind;

  /// Where a right click's menu opens: at the pointer; a finger's, by the
  /// row.
  Offset? get _menuAt =>
      _downKind == PointerDeviceKind.touch ||
          _downKind == PointerDeviceKind.stylus
      ? null
      : _downAt;

  /// From the keyboard, under the row's start, as a menu bar's would.
  Offset? get _keyMenuAt {
    final box = context.findRenderObject();
    return box is RenderBox && box.hasSize
        ? box.localToGlobal(Offset(Space.l, box.size.height))
        : null;
  }

  @override
  Widget build(BuildContext context) {
    final project = widget.project;
    final palette = Palette.of(context);
    final workspace = AppScope.of(context).workspace.workspace;
    final item = widget.item;
    final String name;
    final String line;
    final String projectId;
    final int waiting;
    final Widget glyph;
    final VoidCallback onTap;
    final void Function(Offset? at) menu;
    var waits = false;
    if (item is Pipe) {
      name = item.name;
      line = pipeStatus(item, lead: pipeLead(workspace, item));
      projectId = item.projectId;
      waiting = pipeWaitingAll(workspace, item);
      glyph = PortalGlyph(
        color: item.state == PipeState.PIPE_STATE_CLOSED
            ? palette.textFaint
            : pipeColor,
      );
      onTap = () => _selectPipe(context, item);
      menu = (_) => unawaited(pipeGroupActions(context, item));
    } else {
      final agent = item as Agent;
      name = agent.name;
      final wait = agentWaitLine(agent, workspace);
      line = wait.isEmpty ? agent.role : wait;
      waits = wait.isNotEmpty;
      projectId = agent.projectId;
      waiting = waitingIn([agent]);
      glyph = AgentCharacter(
        agent: agent,
        size: _phoneAvatar(context),
        live: true,
      );
      onTap = () => _selectAgent(context, agent);
      menu = (at) =>
          unawaited(_agentMenu(context, agent, pinRow: false, at: at));
    }
    final where = project && projectId.isNotEmpty
        ? switch (projectById(workspace, projectId)) {
            final project? => _projectPath(workspace, project),
            null => '',
          }
        : '';
    final under = [line, where].where((part) => part.isNotEmpty).join(' · ');
    final row = _Row(
      key: ValueKey(item is Pipe ? 'pipe/${item.id}' : (item as Agent).id),
      height: 40,
      onTap: onTap,
      onSecondaryTap: () => menu(_menuAt),
      onMenuKey: () => menu(_keyMenuAt),
      builder: (context, hovered) => Row(
        children: [
          Padding(
            padding: const EdgeInsets.only(right: Space.s - 2),
            child: SizedBox.square(
              dimension: _phoneAvatar(context),
              child: Center(child: glyph),
            ),
          ),
          Expanded(
            child: _NameOverRole(
              name: name,
              role: under,
              style: TypeScale.of(context).body.copyWith(
                color: palette.text,
                fontWeight: waiting > 0 ? FontWeight.w600 : FontWeight.w400,
              ),
              roleColor: palette.textMuted,
              wait: waits,
            ),
          ),
          if (waiting > 0) _needsYou(waitingLabel(name, waiting), waiting),
        ],
      ),
    );
    return Listener(
      onPointerDown: (event) {
        _downAt = event.position;
        _downKind = event.kind;
      },
      child: row,
    );
  }
}

/// On a phone, the footer's places at the end of the drawer's list, one
/// labelled row each (Map, Usage, Marketplace, Settings, What's new), then
/// what's going on with sign-in and the settings file, and the versions.
class _PhoneFooter extends StatelessWidget {
  const _PhoneFooter({required this.workspace, required this.canAddProvider});

  final Workspace workspace;

  /// Whether the + after the usage circles shows ([_canAddProvider]).
  final bool canAddProvider;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final scope = AppScope.scope(context);
    final type = TypeScale.of(context);
    Widget place(
      AppPage? page,
      String label,
      Widget Function(Color color) glyph, {
      String? glow,
      VoidCallback? onTap,
    }) {
      final row = _Row(
        onTap: onTap ?? () => AppScope.openPage(context, page!),
        builder: (context, hovered) => Row(
          children: [
            SizedBox(
              width: 32 + 16 * (_growth(context, 16) - 1),
              child: Align(
                alignment: AlignmentDirectional.centerStart,
                child: _grown(context, glyph(palette.textMuted), size: 16),
              ),
            ),
            Expanded(
              child: Text(
                label,
                style: type.body.copyWith(color: palette.text),
              ),
            ),
          ],
        ),
      );
      if (glow == null) return row;
      return Glow(
        store: scope.backend.highlights,
        matches: (key) => key == glow,
        child: row,
      );
    }

    final status = _footerStatus(context, workspace);
    return Padding(
      padding: const EdgeInsets.only(top: Space.l),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Container(height: 1, color: palette.hairline),
          const SizedBox(height: Space.s),
          place(
            AppPage.map,
            'Map',
            (color) => ExtensionGlyph(icon: 'network', name: '', color: color),
          ),
          place(
            AppPage.usage,
            'Usage',
            (color) =>
                ExtensionGlyph(icon: 'chart-column', name: '', color: color),
          ),
          place(
            AppPage.monitors,
            'Monitors',
            (color) =>
                ExtensionGlyph(icon: 'alarm-clock', name: '', color: color),
          ),
          // People, only where the backend offers direct messages (its
          // preview, FACTORY_DMS_PREVIEW) until it ships.
          if (peopleAvailable(workspace))
            place(
              null,
              'People',
              (color) => ExtensionGlyph(icon: 'users', name: '', color: color),
              onTap: () => showPeople(context),
            ),
          place(
            AppPage.marketplace,
            'Marketplace',
            (color) => BagGlyph(color: color),
            glow: 'marketplace:',
          ),
          place(
            AppPage.settings,
            'Settings',
            (color) => CogGlyph(color: color),
            glow: 'settings:',
          ),
          place(
            AppPage.changelog,
            "What's new",
            (color) =>
                ExtensionGlyph(icon: 'scroll-text', name: '', color: color),
          ),
          // Who's at work (a tap opens the Map), then how much of each
          // provider's limits is used; a touch and hold for more. With
          // touch the badge and + are a finger tall, their room above
          // in place of this space.
          Padding(
            padding: EdgeInsets.fromLTRB(
              Space.xs,
              touchFirst(context) ? 0 : Space.s,
              Space.xs,
              0,
            ),
            child: _ActivityAndUsage(
              workspace: workspace,
              canAddProvider: canAddProvider,
            ),
          ),
          ForwardingsLine(
            forwards: scope.backend.forwards,
            except: workspace.hasLogin() ? workspace.login.url : '',
            padding: const EdgeInsets.fromLTRB(Space.s, Space.s, Space.s, 0),
          ),
          for (final line in status)
            Padding(
              padding: const EdgeInsets.fromLTRB(Space.s, Space.s, Space.s, 0),
              child: line,
            ),
          Padding(
            padding: const EdgeInsets.fromLTRB(Space.s, Space.m, Space.s, 0),
            child: Text(
              _versions(workspace.version, scope.appBuild.version),
              style: type.caption.copyWith(color: palette.textFaint),
            ),
          ),
        ],
      ),
    );
  }
}

/// Who's at work, then each account's usage circle and the + to add a
/// provider, in one row that wraps from its left edge ([ProviderUsageCircles]).
/// Kept while the providers, the +, and who's at work stay the same.
class _ActivityAndUsage extends StatelessWidget {
  const _ActivityAndUsage({
    required this.workspace,
    required this.canAddProvider,
  });

  final Workspace workspace;
  final bool canAddProvider;

  @override
  Widget build(BuildContext context) {
    final (:working, :total) = teamActivity(workspace);
    return Kept(
      inputs: [workspace.providers, canAddProvider, working, total],
      builder: (context) => ProviderUsageCircles(
        leading: TeamActivity(workspace: workspace),
        providers: workspace.providers,
        onAdd: canAddProvider ? () => AppScope.openProviders(context) : null,
      ),
    );
  }
}

/// Whether the footer offers to add an AI provider (the + after the usage
/// circles): once this Claktory has shown what it has, as the circles do.
/// Not while it doesn't allow this device, or before it ever answered,
/// where Providers would read as if it had none; a
/// moment's reconnecting keeps it, as it keeps the circles.
bool _canAddProvider(Backend backend, Workspace workspace) =>
    backend.refused.value == null &&
    (backend.connected.value || usageMeters(workspace.providers).isNotEmpty);

/// The footer's lines about sign-in and the settings file, when there's
/// something to say: "Signing in to …", "Settings file has an error".
List<Widget> _footerStatus(BuildContext context, Workspace workspace) {
  final palette = Palette.of(context);
  final configError = workspace.configError;
  void openSettings() => AppScope.openProviders(context);
  final status = <Widget>[];
  if (workspace.hasLogin() && !AppScope.pageShown(context, AppPage.settings)) {
    final login = workspace.login;
    var provider = login.providerId;
    for (final candidate in workspace.providers) {
      if (candidate.id == login.providerId) provider = candidate.name;
    }
    final failed = login.error.isNotEmpty;
    status.add(
      Pressable(
        onTap: openSettings,
        builder: (context, hovered) => Row(
          children: [
            if (!failed) ...[const LiveDot(), const SizedBox(width: Space.s)],
            Flexible(
              child: Text(
                failed
                    ? "Couldn't sign in to $provider"
                    : 'Signing in to $provider…',
                style: TypeScale.of(context).caption.copyWith(
                  color: failed
                      ? palette.danger
                      : hovered
                      ? palette.text
                      : palette.textMuted,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
  if (configError.isNotEmpty) {
    status.add(
      Pressable(
        onTap: () => showModal(
          context,
          (context, close) => _ConfigError(message: configError, close: close),
        ),
        builder: (context, hovered) => Text(
          'Settings file has an error',
          style: TypeScale.of(context).caption.copyWith(
            color: palette.danger,
            decoration: hovered ? TextDecoration.underline : null,
            decorationColor: palette.danger,
          ),
        ),
      ),
    );
  }
  return status;
}

/// Under the title bar's room, [list] over [footer]. The footer takes at
/// most half the height: taller (the largest text sizes, an update card),
/// it scrolls, so the list always keeps room and is never covered.
class _ListOverFooter extends StatelessWidget {
  const _ListOverFooter({required this.list, required this.footer});

  final Widget list;
  final Widget footer;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, box) => Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        // The traffic lights' row.
        const TitleSpace(),
        Expanded(child: list),
        ConstrainedBox(
          constraints: BoxConstraints(maxHeight: box.maxHeight / 2),
          child: SingleChildScrollView(primary: false, child: footer),
        ),
      ],
    ),
  );
}

/// Settings and the Marketplace, the version, and sign-in, connection and
/// settings-file state when there is any.
class _Footer extends StatelessWidget {
  const _Footer({
    required this.workspace,
    required this.connected,
    required this.canAddProvider,
    required this.page,
  });

  final Workspace workspace;
  final bool connected;

  /// Whether the + after the usage circles shows ([_canAddProvider]).
  final bool canAddProvider;
  final AppPage page;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final scope = AppScope.scope(context);
    final appVersion = scope.appBuild.version;
    final status = _footerStatus(context, workspace);
    return Container(
      padding: const EdgeInsets.fromLTRB(Space.s, Space.s, Space.s, Space.m),
      decoration: BoxDecoration(
        border: Border(top: BorderSide(color: palette.hairline)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // Links opened from conversations whose pages come back to
          // localhost on the Claktory's machine (a sign-in's own show in
          // Settings); nothing while there are none.
          ForwardingsLine(
            forwards: scope.backend.forwards,
            except: workspace.hasLogin() ? workspace.login.url : '',
            padding: const EdgeInsets.fromLTRB(Space.s, 0, Space.s, Space.s),
          ),
          for (final line in status)
            Padding(
              padding: const EdgeInsets.fromLTRB(Space.s, 0, Space.s, Space.s),
              child: line,
            ),
          // Who's at work, then how much of each provider's limits is used,
          // wrapping together as accounts multiply.
          Padding(
            padding: const EdgeInsets.fromLTRB(Space.xs, 0, Space.xs, Space.xs),
            child: _ActivityAndUsage(
              workspace: workspace,
              canAddProvider: canAddProvider,
            ),
          ),
          // The same buttons while what they show is: the page shown, and
          // the open agent's panes, where a page can show beside it.
          Kept(
            inputs: [
              page,
              scope.backend.workspace.selectedAgent,
              workspace.selectedPipeId,
              workspace.selectedChatId,
              peopleAvailable(workspace),
            ],
            builder: (context) => LayoutBuilder(
              builder: (context, box) => _FooterButtons(
                pages: [
                  Glow(
                    store: scope.backend.highlights,
                    matches: (key) => key == 'settings:',
                    child: GlyphButton(
                      showLabel: true,
                      label: 'Settings',
                      active: AppScope.pageShown(context, AppPage.settings),
                      onTap: () =>
                          AppScope.togglePage(context, AppPage.settings),
                      glyph: (color) => _grownBy(
                        CogGlyph(color: color),
                        size: 16,
                        by: _footerGrowth(context, box.maxWidth),
                      ),
                    ),
                  ),
                  Glow(
                    store: scope.backend.highlights,
                    matches: (key) => _inMore.contains(key),
                    child: Builder(
                      builder: (context) => GlyphButton(
                        showLabel: true,
                        label: 'More',
                        active: _morePages.any(
                          (page) => AppScope.pageShown(context, page),
                        ),
                        onTap: () => unawaited(_moreMenu(context, workspace)),
                        glyph: (color) => _grownBy(
                          MoreGlyph(color: color),
                          size: 16,
                          by: _footerGrowth(context, box.maxWidth),
                        ),
                      ),
                    ),
                  ),
                ],
                // The person, at the end: their profile is at the top of
                // Settings.
                profile: GlyphButton(
                  label: 'Profile',
                  active: false,
                  onTap: () => AppScope.openPage(context, AppPage.settings),
                  glyph: (_) =>
                      const ExcludeSemantics(child: PersonAvatar(size: 20)),
                ),
              ),
            ),
          ),
          // An update ready, beside the version it replaces, until it's
          // installed.
          const UpdateFootBox(
            padding: EdgeInsets.fromLTRB(Space.xs, Space.xs, Space.xs, Space.s),
          ),
          // How it's connected, always in sight: which Claktory this is,
          // and whether what shows is live.
          Padding(
            padding: const EdgeInsets.fromLTRB(Space.s, Space.xs, Space.s, 0),
            child: ConnectionLine(backend: scope.backend),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(Space.s, 2, Space.s, 0),
            // The versions: plain text, as the rail switches and adds
            // Claktories (a phone's list of them).
            child: Text(
              _versions(workspace.version, appVersion),
              style: TextStyles.caption.copyWith(
                color: palette.textFaint,
                fontSize: 11,
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// The pages in the footer's More menu.
const _morePages = [
  AppPage.usage,
  AppPage.monitors,
  AppPage.map,
  AppPage.marketplace,
  AppPage.changelog,
];

/// The highlights of what's in More: they glow on it.
const _inMore = {
  'usage:',
  'monitors:',
  'map:',
  'marketplace:',
  'changelog:',
  'people:',
};

/// The footer's More: Usage, Monitors, Map, Marketplace, People (where it's
/// offered), then What's new, each with its glyph, the page shown checked.
/// With a pointer a menu over the button; by touch a popover from it.
Future<void> _moreMenu(BuildContext context, Workspace workspace) async {
  PointerMenuItem<String> item(
    AppPage? page,
    String label,
    Widget Function(Color color) glyph,
  ) => PointerMenuItem(
    label,
    page?.name ?? 'people',
    glyph: glyph,
    checked: page != null && AppScope.pageShown(context, page),
  );
  final items = <PointerMenuItem<String>?>[
    item(
      AppPage.usage,
      'Usage',
      (color) => ExtensionGlyph(icon: 'chart-column', name: '', color: color),
    ),
    item(
      AppPage.monitors,
      'Monitors',
      (color) => ExtensionGlyph(icon: 'alarm-clock', name: '', color: color),
    ),
    item(
      AppPage.map,
      'Map',
      (color) => ExtensionGlyph(icon: 'network', name: '', color: color),
    ),
    item(AppPage.marketplace, 'Marketplace', (color) => BagGlyph(color: color)),
    if (peopleAvailable(workspace))
      item(
        null,
        'People',
        (color) => ExtensionGlyph(icon: 'users', name: '', color: color),
      ),
    null,
    item(
      AppPage.changelog,
      "What's new",
      (color) => ExtensionGlyph(icon: 'scroll-text', name: '', color: color),
    ),
  ];
  final String? chosen;
  if (touchFirst(context)) {
    chosen = await showActions<String>(context, actions: sheetActionsOf(items));
  } else {
    final box = context.findRenderObject();
    final rows = items.whereType<PointerMenuItem<String>>().length;
    // Above the button, as a menu from the foot of a window opens.
    final at = box is RenderBox && box.hasSize
        ? box.localToGlobal(Offset(0, -(rows * 28 + Space.s * 3 + 2)))
        : Offset.zero;
    chosen = await showPointerMenu<String>(
      context,
      at: at,
      items: items,
      label: 'More',
    );
  }
  if (chosen == null || !context.mounted) return;
  if (chosen == 'people') {
    showPeople(context);
    return;
  }
  AppScope.togglePage(context, AppPage.values.byName(chosen));
}

/// The footer's buttons: the pages, then the person at the end. On a Mac a
/// line of 28px buttons (two in a narrow sidebar); with a finger's targets (an iPad's sidebar,
/// [touchFirst]) the pages wrap onto more lines in the room beside the
/// person rather than run past the sidebar's edge.
class _FooterButtons extends StatelessWidget {
  const _FooterButtons({required this.pages, required this.profile});

  final List<Widget> pages;
  final Widget profile;

  // In a sidebar too narrow for all of them in a line, the last pages go
  // on a second line beside the person, rather than past the edge.
  @override
  Widget build(BuildContext context) => _BesideProfile(
    spacing: touchFirst(context) ? 0 : Space.xs,
    children: [...pages, profile],
  );
}

/// Its children but the last in lines, as a Wrap lays them out, beside the
/// last at the end of the first line; where one is wider than the room
/// beside it (Settings at the largest text), the lines take the whole width
/// and the last follows them, at the end of the last line where it fits.
class _BesideProfile extends MultiChildRenderObjectWidget {
  const _BesideProfile({required this.spacing, required super.children});

  final double spacing;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderBesideProfile(spacing);

  @override
  void updateRenderObject(
    BuildContext context,
    _RenderBesideProfile renderObject,
  ) => renderObject.spacing = spacing;
}

class _BesideProfileData extends ContainerBoxParentData<RenderBox> {}

class _RenderBesideProfile extends RenderBox
    with
        ContainerRenderObjectMixin<RenderBox, _BesideProfileData>,
        RenderBoxContainerDefaultsMixin<RenderBox, _BesideProfileData> {
  _RenderBesideProfile(this._spacing);

  double _spacing;
  set spacing(double value) {
    if (value == _spacing) return;
    _spacing = value;
    markNeedsLayout();
  }

  @override
  void setupParentData(RenderBox child) {
    if (child.parentData is! _BesideProfileData) {
      child.parentData = _BesideProfileData();
    }
  }

  /// Where each child goes and how tall it all is, given each child's size
  /// in [width].
  (List<Offset>, double) _arrange(
    double width,
    Size Function(RenderBox child, BoxConstraints constraints) sizeOf,
  ) {
    final children = getChildrenAsList();
    if (children.isEmpty) return (const [], 0);
    final loose = BoxConstraints(maxWidth: width);
    final sizes = [for (final child in children) sizeOf(child, loose)];
    final profile = sizes.last;
    final pages = sizes.sublist(0, sizes.length - 1);
    final beside = width - profile.width - _spacing;
    final besideIt = pages.every((page) => page.width <= beside);
    final room = besideIt ? beside : width;
    final offsets = <Offset>[];
    var x = 0.0;
    var y = 0.0;
    var line = 0.0;
    for (final page in pages) {
      if (x > 0 && x + page.width > room) {
        y += line + _spacing;
        x = 0;
        line = 0;
      }
      offsets.add(Offset(x, y));
      x += page.width + _spacing;
      line = math.max(line, page.height);
    }
    final end = width - profile.width;
    if (besideIt) {
      offsets.add(Offset(end, 0));
      return (offsets, math.max(y + line, profile.height));
    }
    if (x <= end) {
      offsets.add(Offset(end, y));
      return (offsets, y + math.max(line, profile.height));
    }
    final below = y + line + _spacing;
    offsets.add(Offset(end, below));
    return (offsets, below + profile.height);
  }

  @override
  void performLayout() {
    final width = constraints.maxWidth;
    final (offsets, height) = _arrange(width, (child, constraints) {
      child.layout(constraints, parentUsesSize: true);
      return child.size;
    });
    var index = 0;
    for (var child = firstChild; child != null; child = childAfter(child)) {
      (child.parentData! as _BesideProfileData).offset = offsets[index++];
    }
    size = constraints.constrain(Size(width, height));
  }

  @override
  Size computeDryLayout(BoxConstraints constraints) {
    final (_, height) = _arrange(
      constraints.maxWidth,
      (child, constraints) => child.getDryLayout(constraints),
    );
    return constraints.constrain(Size(constraints.maxWidth, height));
  }

  @override
  double computeMinIntrinsicWidth(double height) {
    var widest = 0.0;
    for (var child = firstChild; child != null; child = childAfter(child)) {
      widest = math.max(widest, child.getMinIntrinsicWidth(height));
    }
    return widest;
  }

  @override
  double computeMaxIntrinsicWidth(double height) {
    var total = 0.0;
    for (var child = firstChild; child != null; child = childAfter(child)) {
      total += child.getMaxIntrinsicWidth(height) + _spacing;
    }
    return math.max(0, total - _spacing);
  }

  @override
  double computeMinIntrinsicHeight(double width) =>
      computeDryLayout(BoxConstraints(maxWidth: width)).height;

  @override
  double computeMaxIntrinsicHeight(double width) =>
      computeMinIntrinsicHeight(width);

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) =>
      defaultHitTestChildren(result, position: position);

  @override
  void paint(PaintingContext context, Offset offset) =>
      defaultPaint(context, offset);
}

class _ConfigError extends StatefulWidget {
  const _ConfigError({required this.message, required this.close});

  final String message;
  final VoidCallback close;

  @override
  State<_ConfigError> createState() => _ConfigErrorState();
}

class _ConfigErrorState extends State<_ConfigError> {
  bool restoring = false;
  String? failure;

  Future<void> restore() async {
    setState(() {
      restoring = true;
      failure = null;
    });
    try {
      await AppScope.of(context).restoreSettings();
      widget.close();
    } on RequestFailure catch (error) {
      if (!mounted) return;
      setState(() {
        restoring = false;
        failure = error.message;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.escape): widget.close,
      },
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            'Your settings file has an error',
            style: TextStyles.emphasis.copyWith(color: palette.text),
          ),
          const SizedBox(height: Space.s),
          Text(
            'Claktory is still using your last working settings. Restore '
            'them to replace the broken file. A copy of it is kept.',
            style: TextStyles.body.copyWith(color: palette.textMuted),
          ),
          const SizedBox(height: Space.l),
          CodeBlock(widget.message, color: palette.danger),
          if (failure != null) ...[
            const SizedBox(height: Space.m),
            ErrorLine(
              failure!,
              about: "Restoring the last working settings didn't work.",
              style: TextStyles.body.copyWith(color: palette.danger),
            ),
          ],
          const SizedBox(height: Space.xl),
          // A line of its own for what doesn't fit beside the rest (Rivet's
          // wait, while it waits).
          Wrap(
            alignment: WrapAlignment.end,
            crossAxisAlignment: WrapCrossAlignment.center,
            spacing: Space.s,
            runSpacing: Space.s,
            children: [
              Button(label: 'Close', onPressed: widget.close),
              TellRivet(
                error: widget.message,
                about: 'The settings file has an error.',
                onTold: widget.close,
              ),
              Button(
                label: 'Restore last working settings',
                onPressed: restoring ? null : restore,
                primary: true,
              ),
            ],
          ),
        ],
      ),
    );
  }
}

/// Which Factory this is: the backend's version, and the app's too when it
/// differs.
String _versions(String backend, String app) {
  // Versions carry their "v".
  final (b, a) = (versionLabel(backend), versionLabel(app));
  if (backend.isEmpty) return 'Claktory · this app $a';
  return backend == app ? 'Claktory $b' : 'Claktory $b · this app $a';
}

/// A [Draggable] that starts only once the pointer has moved a few pixels,
/// like a native drag. Flutter's starts after one pixel for a mouse, so a
/// click with a slight jiggle became a drag (and no click). A finger (or
/// pen) starts one only by holding still a moment, as on iPhone: a finger
/// that moves first scrolls the list.
class _SidebarDraggable<T extends Object> extends Draggable<T> {
  const _SidebarDraggable({
    required super.child,
    required super.feedback,
    super.data,
    super.childWhenDragging,
    super.dragAnchorStrategy,
    super.onDragStarted,
    super.onDragUpdate,
    super.onDragEnd,
  });

  @override
  MultiDragGestureRecognizer createRecognizer(
    GestureMultiDragStartCallback onStart,
  ) =>
      _SlopDragRecognizer(allowedButtonsFilter: allowedButtonsFilter)
        ..onStart = onStart;
}

/// A [_SidebarDraggable] a pointer drags (a mouse, a trackpad) and a
/// finger doesn't: its touch and hold is the row's menu.
class _PointerDraggable<T extends Object> extends Draggable<T> {
  const _PointerDraggable({
    required super.child,
    required super.feedback,
    super.data,
    super.childWhenDragging,
    super.dragAnchorStrategy,
  });

  @override
  MultiDragGestureRecognizer createRecognizer(
    GestureMultiDragStartCallback onStart,
  ) => _SlopDragRecognizer(
    allowedButtonsFilter: allowedButtonsFilter,
    supportedDevices: const {
      PointerDeviceKind.mouse,
      PointerDeviceKind.trackpad,
    },
  )..onStart = onStart;
}

/// How far the pointer moves before a press becomes a drag.
const _dragSlop = 4.0;

class _SlopDragRecognizer extends MultiDragGestureRecognizer {
  _SlopDragRecognizer({super.allowedButtonsFilter, super.supportedDevices})
    : super(debugOwner: null);

  @override
  MultiDragPointerState createNewPointerState(PointerDownEvent event) =>
      switch (event.kind) {
        PointerDeviceKind.touch ||
        PointerDeviceKind.stylus ||
        PointerDeviceKind.invertedStylus => _HoldPointerState(
          event.position,
          event.kind,
          gestureSettings,
        ),
        _ => _SlopPointerState(event.position, event.kind, gestureSettings),
      };

  @override
  String get debugDescription => 'sidebar drag';
}

class _SlopPointerState extends MultiDragPointerState {
  _SlopPointerState(super.initialPosition, super.kind, super.gestureSettings);

  @override
  void checkForResolutionAfterMove() {
    if (pendingDelta!.distance >
        math.max(_dragSlop, computeHitSlop(kind, gestureSettings))) {
      resolve(GestureDisposition.accepted);
    }
  }

  @override
  void accepted(GestureMultiDragStartCallback starter) =>
      starter(initialPosition);
}

/// How long a finger holds still before it picks a row up.
const sidebarHoldToDrag = kLongPressTimeout;

/// A finger: it picks the row up once it has held still for
/// [sidebarHoldToDrag]; moving first lets the list scroll instead.
class _HoldPointerState extends MultiDragPointerState {
  _HoldPointerState(super.initialPosition, super.kind, super.gestureSettings) {
    _timer = Timer(sidebarHoldToDrag, _held);
  }

  Timer? _timer;
  GestureMultiDragStartCallback? _starter;

  void _held() {
    _timer = null;
    final starter = _starter;
    if (starter != null) {
      _starter = null;
      _pickUp(starter);
    } else {
      resolve(GestureDisposition.accepted);
    }
  }

  /// The row comes up under the finger, with a tick.
  void _pickUp(GestureMultiDragStartCallback starter) {
    HapticFeedback.selectionClick();
    starter(initialPosition);
  }

  @override
  void checkForResolutionAfterMove() {
    if (_timer == null) return;
    if (pendingDelta!.distance > computeHitSlop(kind, gestureSettings)) {
      // Moved before holding: a scroll, not a drag.
      _timer?.cancel();
      _timer = null;
      resolve(GestureDisposition.rejected);
    }
  }

  @override
  void accepted(GestureMultiDragStartCallback starter) {
    if (_timer == null) {
      _pickUp(starter);
    } else {
      // Won the arena before the hold ended: start once it does.
      _starter = starter;
    }
  }

  @override
  void dispose() {
    _timer?.cancel();
    _timer = null;
    super.dispose();
  }
}

/// Groups' heading, styled as Chats': its name, and New group's "+" for
/// those who may make one. A tap opens every group.
class _GroupsHeading extends StatelessWidget {
  const _GroupsHeading({required this.rooms});

  final Rooms rooms;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: rooms,
    builder: (context, _) => _SectionHeading(
      label: 'Groups',
      open: true,
      count: rooms.rooms.length,
      waiting: 0,
      onToggle: () => openGroups(context, rooms),
      trailing: [
        if (rooms.mayCreate)
          _QuietPlus(
            tip: 'New group',
            onTap: () => unawaited(newGroup(context, rooms)),
          ),
      ],
    ),
  );
}

/// The person's groups, the latest first, each a row as a chat's: the
/// people glyph and its name, bold with how many are new while something
/// is. With none, what's to come.
class _Groups extends StatelessWidget {
  const _Groups({required this.rooms, required this.page});

  final Rooms rooms;
  final AppPage page;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([rooms, openRoomOf(rooms)]),
    builder: (context, _) {
      final palette = Palette.of(context);
      final open = page == AppPage.messages ? openRoomOf(rooms).value : null;
      if (rooms.loaded && rooms.rooms.isEmpty || rooms.problem != null) {
        return Padding(
          padding: const EdgeInsets.fromLTRB(Space.s, 2, Space.s, Space.xs),
          child: Text(
            rooms.problem != null && !rooms.loaded
                ? groupsProblemText(rooms, rooms.problem!)
                : rooms.rooms.isEmpty
                ? noGroupsText(rooms)
                : groupsProblemText(rooms, rooms.problem!),
            style: TypeScale.of(context).caption
                .copyWith(color: palette.textFaint),
          ),
        );
      }
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final room in rooms.rooms)
            _GroupRow(
              key: ValueKey('room-row:${room.id}'),
              rooms: rooms,
              room: room,
              selected: room.id == open,
            ),
        ],
      );
    },
  );
}

class _GroupRow extends StatelessWidget {
  const _GroupRow({
    super.key,
    required this.rooms,
    required this.room,
    required this.selected,
  });

  final Rooms rooms;
  final RoomSummary room;
  final bool selected;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final title = rooms.title(room);
    final unread = room.unread;
    return Semantics(
      container: true,
      button: true,
      label: groupRowLabel(title, unread),
      selected: selected,
      excludeSemantics: true,
      onTap: () => openRoom(context, rooms, room.id),
      child: _Row(
        selected: selected,
        onTap: () => openRoom(context, rooms, room.id),
        builder: (context, hovered) => Row(
          children: [
            Padding(
              padding: const EdgeInsets.only(right: Space.s - 2),
              child: SizedBox.square(
                dimension: touchFirst(context) ? _phoneAvatar(context) : 24,
                child: Center(
                  child: _grown(
                    context,
                    ExtensionGlyph(
                      icon: 'users',
                      name: '',
                      color: selected || hovered
                          ? palette.textMuted
                          : palette.textFaint,
                      size: 16,
                    ),
                    size: 16,
                  ),
                ),
              ),
            ),
            Expanded(
              child: Text(
                nameInText(title),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: type.body.copyWith(
                  color: selected || hovered || unread > 0
                      ? palette.text
                      : palette.textMuted,
                  fontWeight: unread > 0
                      ? FontWeight.w600
                      : selected
                      ? FontWeight.w500
                      : FontWeight.w400,
                ),
              ),
            ),
            if (unread > 0)
              Padding(
                padding: const EdgeInsets.only(left: Space.s, right: Space.xs),
                child: Text(
                  unread > 99 ? '99+' : '$unread',
                  style: type.caption.copyWith(color: palette.textMuted),
                ),
              ),
          ],
        ),
      ),
    );
  }
}
