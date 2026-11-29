// Project groups: projects gathered under named rows in the sidebar's
// Projects, one level deep, such as a product's projects under its name.
// Arrangement only: a project in a group works as it did outside one, its
// messaging, leads, pipes and archiving unchanged. The groups, their order,
// which projects they hold and whether they're folded live in the
// Claktory (Workspace.project_groups, Project.group_id), so every device
// shows the same. Here: the group's glyph and words, a project's Move to
// group… and Remove from group, a group's Rename group… and Delete
// group…, and the forms they open. The rows themselves are the sidebar's
// (sidebar.dart).
import 'dart:async';

import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'controls.dart';
import 'forms.dart';
import 'mobile/presentation.dart' show SheetAction, showActions;
import 'pinned_agents.dart'
    show PointerMenuItem, sheetActionsOf, showPointerMenu;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';

/// The project groups, in their order (ProjectGroup.position).
List<ProjectGroup> projectGroupsOf(Workspace workspace) =>
    [...workspace.projectGroups]
      ..sort((a, b) => a.position.compareTo(b.position));

/// The group [project] is in, if it's still there.
ProjectGroup? projectGroupOf(Workspace workspace, Project project) {
  if (project.groupId.isEmpty) return null;
  for (final group in workspace.projectGroups) {
    if (group.id == project.groupId) return group;
  }
  return null;
}

/// The Projects section's rows: each group with its projects not archived
/// (in the projects' own order), then the projects in none. A project whose
/// group is gone counts as in none, so every project shows.
({List<(ProjectGroup, List<Project>)> groups, List<Project> loose})
projectRowsOf(Workspace workspace) {
  final groups = projectGroupsOf(workspace);
  final ids = {for (final group in groups) group.id};
  final shown = [
    for (final project in workspace.projects)
      if (!project.archived) project,
  ];
  return (
    groups: [
      for (final group in groups)
        (
          group,
          [
            for (final project in shown)
              if (project.groupId == group.id) project,
          ],
        ),
    ],
    loose: [
      for (final project in shown)
        if (!ids.contains(project.groupId)) project,
    ],
  );
}

/// How many projects a group holds, as its row says: "1 project".
String projectCount(int count) => count == 1 ? '1 project' : '$count projects';

/// What VoiceOver reads for a group's row: "Clients, group, 4 projects,
/// 2 need you, collapsed".
String projectGroupLabel(
  ProjectGroup group,
  int projects, {
  int waiting = 0,
  bool unseen = false,
}) => [
  group.name,
  'group',
  projectCount(projects),
  if (waiting > 0) '$waiting need you',
  if (unseen && waiting == 0) 'something new',
  group.collapsed ? 'collapsed' : 'expanded',
].join(', ');

/// A project group's glyph: layers, a stack of projects.
class ProjectGroupGlyph extends StatelessWidget {
  const ProjectGroupGlyph({super.key, required this.color, this.size = 14});

  final Color color;
  final double size;

  @override
  Widget build(BuildContext context) =>
      ExtensionGlyph(icon: 'layers', name: '', color: color, size: size);
}

/// [project]'s items about its group, for its menu: Move to group…, and
/// Remove from group while it's in one.
List<PointerMenuItem<String>> projectGroupItems(
  Workspace workspace,
  Project project,
) => [
  PointerMenuItem(
    'Move to group…',
    'group-move',
    glyph: (color) => ProjectGroupGlyph(color: color),
  ),
  if (projectGroupOf(workspace, project) != null)
    const PointerMenuItem('Remove from group', 'group-remove'),
];

/// Does what [projectGroupItems]' [chosen] says, if it's one of theirs:
/// true when it was.
Future<bool> projectGroupChosen(
  BuildContext context,
  Project project,
  String chosen, {
  Offset? at,
}) async {
  switch (chosen) {
    case 'group-move':
      await moveProjectToGroup(context, project, at: at);
      return true;
    case 'group-remove':
      await _setGroup(_Origin(context), project, '');
      return true;
  }
  return false;
}

/// Moves [project] into a group chosen from a list of them (the one it's
/// in left out), or into a new one (New group…): a menu at [at] with a
/// pointer, else the actions sheet.
Future<void> moveProjectToGroup(
  BuildContext context,
  Project project, {
  Offset? at,
}) async {
  final origin = _Origin(context);
  final workspace = AppScope.of(context).workspace.workspace;
  final items = <PointerMenuItem<String>?>[
    for (final group in projectGroupsOf(workspace))
      if (group.id != project.groupId)
        PointerMenuItem(
          group.name,
          group.id,
          glyph: (color) => ProjectGroupGlyph(color: color),
        ),
    if (workspace.projectGroups.any((group) => group.id != project.groupId))
      null,
    const PointerMenuItem('New group…', ''),
  ];
  final chosen = at != null
      ? await showPointerMenu<String>(
          context,
          at: at,
          items: items,
          label: 'Move ${project.name} to group',
        )
      : await showActions<String>(
          context,
          title: 'Move ${project.name} to group',
          actions: sheetActionsOf(items),
          beside: true,
        );
  if (chosen == null) return;
  final here = origin.context;
  if (here == null || !here.mounted) return;
  if (chosen.isEmpty) {
    await newProjectGroup(here, project: project);
  } else {
    await _setGroup(origin, project, chosen);
  }
}

/// Drops [project] on [group]'s row: it moves in, as Move to group… does.
void dropProjectOnGroup(
  BuildContext context,
  Project project,
  ProjectGroup group,
) {
  if (project.groupId == group.id) return;
  unawaited(_setGroup(_Origin(context), project, group.id));
}

/// Where what follows a choice shows: the row it came from while it's
/// there, else the list around it (the sidebar's). A menu left open can
/// outlive its row: a group above it deleted from another device shifts
/// the rows under it, and a move that fails then must still say so.
class _Origin {
  _Origin(this.row)
    : list = row.findAncestorStateOfType<ScrollableState>()?.context;

  final BuildContext row;
  final BuildContext? list;

  BuildContext? get context => row.mounted
      ? row
      : list != null && list!.mounted
      ? list
      : null;
}

/// Puts [project] in [groupId] ("" for none), saying why if the Claktory
/// won't.
Future<void> _setGroup(_Origin origin, Project project, String groupId) async {
  final here = origin.context;
  if (here == null || !here.mounted) return;
  final backend = AppScope.of(here);
  try {
    await backend.setProjectGroup(project.id, groupId);
  } on RequestFailure catch (failure) {
    final there = origin.context;
    if (there == null || !there.mounted) return;
    await showActions<void>(
      there,
      title: groupId.isEmpty
          ? "Couldn't remove ${project.name} from its group"
          : "Couldn't move ${project.name}",
      message: failure.message,
      actions: const [],
      cancelLabel: 'OK',
    );
  }
}

/// A group's menu, from its row's right click, touch and hold, ⋯ or the
/// keyboard: Rename group… and Delete group…. With a pointer, a menu at
/// [at] (global); by touch, the actions sheet.
Future<void> projectGroupMenu(
  BuildContext context,
  ProjectGroup group, {
  Offset? at,
}) async {
  final origin = _Origin(context);
  const items = <PointerMenuItem<String>?>[
    PointerMenuItem('Rename group…', 'rename'),
    PointerMenuItem('Delete group…', 'delete'),
  ];
  final action = at != null
      ? await showPointerMenu<String>(
          context,
          at: at,
          items: items,
          label: group.name,
        )
      : await showActions<String>(
          context,
          title: group.name,
          actions: const [
            SheetAction('Rename group…', 'rename'),
            SheetAction('Delete group…', 'delete', destructive: true),
          ],
          beside: true,
        );
  final here = origin.context;
  if (here == null || !here.mounted) return;
  switch (action) {
    case 'rename':
      await showModal(
        here,
        (context, close) => _GroupNameForm(group: group, close: close),
      );
    case 'delete':
      await deleteProjectGroup(here, group);
  }
}

/// A new group, first in the list, [project] moved into it when it's made
/// from a project's Move to group….
Future<void> newProjectGroup(BuildContext context, {Project? project}) =>
    showModal(
      context,
      (context, close) => _GroupNameForm(project: project, close: close),
    );

/// Deletes [group] once the person says so; its projects stay, outside any
/// group.
Future<void> deleteProjectGroup(
  BuildContext context,
  ProjectGroup group,
) async {
  final backend = AppScope.of(context);
  final count = projectRowsOf(backend.workspace.workspace).groups
      .where((row) => row.$1.id == group.id)
      .fold(0, (sum, row) => sum + row.$2.length);
  final sure = await showActions<bool>(
    context,
    title: 'Delete the group “${group.name}”?',
    message: count == 0
        ? 'Nothing else changes.'
        : '${count == 1 ? 'Its project stays' : 'Its $count projects stay'}, '
              'just outside any group. Nothing about '
              '${count == 1 ? 'it' : 'them'} changes.',
    actions: const [SheetAction('Delete group', true, destructive: true)],
  );
  if (sure != true) return;
  fireAndLog(backend.deleteProjectGroup(group.id));
}

/// Folds every group and every project, or opens them all: the Projects
/// heading's Collapse all and Expand all.
void foldAllProjects(Backend backend, {required bool collapsed}) {
  final workspace = backend.workspace.workspace;
  for (final group in workspace.projectGroups) {
    if (group.collapsed != collapsed) {
      fireAndLog(backend.setProjectGroupCollapsed(group.id, collapsed));
    }
  }
  for (final project in workspace.projects) {
    if (!project.archived && project.collapsed != collapsed) {
      fireAndLog(backend.setProjectCollapsed(project.id, collapsed));
    }
  }
}

/// New group (from the Projects heading, or a project's Move to group…) or
/// Rename group (from a group): its name, refused names said as the
/// Claktory says them.
class _GroupNameForm extends StatefulWidget {
  const _GroupNameForm({required this.close, this.group, this.project});

  /// The group to rename; null for a new one.
  final ProjectGroup? group;

  /// The project that moves into the new group.
  final Project? project;
  final VoidCallback close;

  @override
  State<_GroupNameForm> createState() => _GroupNameFormState();
}

class _GroupNameFormState extends State<_GroupNameForm> {
  late final _name = TextEditingController(text: widget.group?.name ?? '');
  var _saving = false;
  String? _error;

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    if (_saving) return;
    setState(() {
      _saving = true;
      _error = null;
    });
    final backend = AppScope.of(context);
    final name = _name.text.trim();
    try {
      if (widget.group case final group?) {
        if (name != group.name) {
          await backend.renameProjectGroup(group.id, name);
        }
      } else {
        await backend.createProjectGroup(
          name,
          projectId: widget.project?.id ?? '',
        );
      }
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
  Widget build(BuildContext context) {
    final renaming = widget.group != null;
    final project = widget.project;
    return FormFrame(
      title: renaming ? 'Rename group' : 'New group',
      body: project == null ? null : '${project.name} moves into it.',
      error: _error,
      submitLabel: renaming ? 'Save' : 'Create',
      onSubmit: _saving ? null : _save,
      onCancel: widget.close,
      fields: [
        Field(
          label: 'Name',
          child: TextField(
            controller: _name,
            autofocus: true,
            placeholder: 'Clients',
            onSubmitted: (_) => _save(),
          ),
        ),
      ],
    );
  }
}
