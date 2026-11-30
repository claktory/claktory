import 'package:flutter/widgets.dart';

import 'backend.dart' show Backend;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';

/// The computer the paths shown under it are on: an agent's on another
/// computer are paths there (its panes, its conversation, its requests), so
/// a file opened there is read there. Empty for this Claktory's own.
class FilesOn extends InheritedWidget {
  const FilesOn({super.key, required this.computerId, required super.child});

  /// The paths [agent] shows: on the computer it works on.
  FilesOn.agent(Agent? agent, {super.key, required super.child})
    : computerId = agent?.computerId ?? '';

  final String computerId;

  /// The computer [context]'s paths are on, depending on it.
  static String of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<FilesOn>()?.computerId ?? '';

  /// The computer [context]'s paths are on, for a read asked for now.
  static String at(BuildContext context) =>
      context.getInheritedWidgetOfExactType<FilesOn>()?.computerId ?? '';

  /// The computer [path], a file shown under [context], is on: that of an
  /// agent's checkout on another computer when it's in one the project's
  /// Files listed; this Claktory's for one in a project's own folders,
  /// opened from its Files beside an agent on another computer; else
  /// [context]'s.
  static String forFile(BuildContext context, String path) =>
      fileComputer(AppScope.of(context), of(context), path);

  @override
  bool updateShouldNotify(FilesOn old) => old.computerId != computerId;
}

/// The computer [path] is on, shown where [shown]'s paths are (an agent's
/// computer, or empty for this Claktory's): that of an agent's checkout on
/// another computer when it's in one the project's Files listed; this
/// Claktory's for one in a project's own folders, opened beside an agent
/// on another computer; else [shown].
String fileComputer(Backend backend, String shown, String path) {
  final workspace = backend.workspace;
  final explorers = backend.explorer;
  for (final project in workspace.workspace.projects) {
    for (final root in explorers.of(project.id)?.folders ?? <ExplorerRoot>[]) {
      if (root.computerId.isNotEmpty && _within(path, root.path)) {
        return root.computerId;
      }
    }
  }
  if (shown.isEmpty) return '';
  for (final project in workspace.workspace.projects) {
    if (_within(path, project.path) ||
        project.folders.any((folder) => _within(path, folder.path))) {
      return '';
    }
  }
  return shown;
}

/// Whether [path] is [folder] or in it.
bool _within(String path, String folder) {
  if (folder.isEmpty) return false;
  if (path == folder) return true;
  final end = folder.endsWith('/') || folder.endsWith(r'\');
  return path.startsWith(end ? folder : '$folder/') ||
      path.startsWith(end ? folder : '$folder\\');
}
