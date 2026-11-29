// Files an agent names in its words (a reply, a request's text), opening
// as links do: which of the paths it wrote are files is the backend's to
// say, since only it knows the folder the agent works in and what's
// there. The app keeps the answers in memory only, as a cache of what the
// backend said.
import 'dart:async';

import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'identity.dart';
import 'layout.dart';
import 'mobile/navigation.dart' show PhoneRoutesScope;
import 'needs_you_focus.dart' show openOverStage;
import 'protocol/factory/v1/factory.pb.dart' show AgentPathKind;
import 'scope.dart';

/// Which of the paths agents wrote are files, by agent: asked of the
/// backend in batches as text naming them is shown, and kept for the
/// app's run. A path that wasn't a file is asked again after a while, as
/// the agent may make it.
class AgentFiles extends ChangeNotifier {
  AgentFiles(this._lookup);

  static final _stores = Expando<AgentFiles>();

  /// [backend]'s.
  static AgentFiles of(Backend backend) =>
      _stores[backend] ??= AgentFiles((agentId, paths) async {
        final found = await backend.resolveAgentPaths(agentId, paths);
        return {
          for (final path in found)
            if (path.kind == AgentPathKind.AGENT_PATH_KIND_FILE)
              path.written: path.path,
        };
      });

  /// Asks the backend where each of an agent's written paths is: the
  /// absolute path of each that's a file, keyed by the path as written.
  final Future<Map<String, String>> Function(String agentId, List<String> paths)
  _lookup;

  /// The most paths one request asks about.
  static const batch = 200;

  /// How long a path that wasn't a file is taken as none before it's
  /// asked about again.
  static const again = Duration(seconds: 20);

  final _known = <(String, String), ({String path, DateTime at})>{};
  final _asking = <String, Set<String>>{};
  final _inFlight = <(String, String)>{};
  var _scheduled = false;
  var _disposed = false;

  /// Where [written] is, when it's a file [agentId] can mean by it: its
  /// absolute path. Null while that isn't known yet (it's asked about,
  /// and listeners hear when it's answered) or when it's no file.
  String? file(String agentId, String written) {
    final key = (agentId, written);
    final known = _known[key];
    if (known == null ||
        (known.path.isEmpty && DateTime.now().difference(known.at) > again)) {
      _ask(agentId, written);
    }
    return known == null || known.path.isEmpty ? null : known.path;
  }

  void _ask(String agentId, String written) {
    if (_inFlight.contains((agentId, written))) return;
    _inFlight.add((agentId, written));
    (_asking[agentId] ??= {}).add(written);
    if (_scheduled) return;
    _scheduled = true;
    // After the build that found them, all at once.
    scheduleMicrotask(_send);
  }

  Future<void> _send() async {
    _scheduled = false;
    final asking = Map.of(_asking);
    _asking.clear();
    for (final MapEntry(key: agentId, value: written) in asking.entries) {
      final all = written.toList();
      for (var start = 0; start < all.length; start += batch) {
        final paths = all.sublist(start, (start + batch).clamp(0, all.length));
        unawaited(_resolve(agentId, paths));
      }
    }
  }

  Future<void> _resolve(String agentId, List<String> paths) async {
    Map<String, String> found;
    try {
      found = await _lookup(agentId, paths);
    } on Object {
      // Not answered (the connection dropped, an older Claktory): taken
      // as no file for now, and asked again later.
      found = const {};
    }
    if (_disposed) return;
    final now = DateTime.now();
    for (final path in paths) {
      _inFlight.remove((agentId, path));
      _known[(agentId, path)] = (path: found[path] ?? '', at: now);
    }
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }
}

/// The agent whose words show under it, for the paths in them: a
/// conversation's agent, or a request's. Text under it that names a file
/// shows the name as a link that opens it.
class FilesOf extends InheritedNotifier<AgentFiles> {
  const FilesOf({
    super.key,
    required this.agentId,
    required AgentFiles files,
    required super.child,
  }) : super(notifier: files);

  final String agentId;

  /// The file [written] names, for the agent above [context]: its absolute
  /// path, or null (no agent above, not known yet, or no file).
  static String? file(BuildContext context, String written) {
    final scope = context.dependOnInheritedWidgetOfExactType<FilesOf>();
    if (scope == null || scope.agentId.isEmpty) return null;
    return scope.notifier?.file(scope.agentId, written);
  }

  /// The agent above [context], if any.
  static String? agentOf(BuildContext context) =>
      context.getInheritedWidgetOfExactType<FilesOf>()?.agentId;

  @override
  bool updateShouldNotify(FilesOf oldWidget) =>
      oldWidget.agentId != agentId || super.updateShouldNotify(oldWidget);
}

/// Whether [text], as inline code, could be a path: no spaces, not an
/// address or an expression, with a folder in it or a name with an
/// extension ("mac-backup-guide.md", "src/lib.rs", "~/notes").
bool pathLike(String text) {
  if (text.length < 2 || text.length > 400) return false;
  if (text.contains(RegExp(r'\s')) || text.contains('://')) return false;
  if (text.contains(RegExp(r'''[()<>{}\[\]=;|*?$"'`,]'''))) return false;
  if (text.startsWith('-')) return false;
  if (text.contains('/')) return text != '/' && !text.endsWith('//');
  if (text.contains('@')) return false;
  return RegExp(r'[^.\s]\.[A-Za-z0-9]{1,10}$').hasMatch(text);
}

/// The absolute and home paths in a run of plain text ("/Users/…/a.md",
/// "~/notes/plan.md"), each with where it starts, leaving off a sentence's
/// last mark after it.
Iterable<({int start, String path})> pathsIn(String text) sync* {
  for (final match in _bare.allMatches(text)) {
    var path = match.group(1)!;
    while (path.isNotEmpty && '.,:;!?'.contains(path[path.length - 1])) {
      path = path.substring(0, path.length - 1);
    }
    if (!path.substring(1).contains('/') && !path.startsWith('~/')) continue;
    if (path.length < 3) continue;
    yield (start: match.start + match.group(0)!.indexOf(path), path: path);
  }
}

final _bare = RegExp(r'''(?:^|[\s(\[])(~?/[^\s<>()\[\]"'`]+)''');

/// Opens [path] beside [agentId]'s conversation: over focus mode's stage
/// when that shows, else in the pane it opened in ([pane]) while that
/// still shows it, the pane that shows it now, or a new one; on a phone
/// as a page over the conversation. A file already showing comes forward
/// with a glow.
void openAgentFile(
  BuildContext context, {
  required String agentId,
  required String path,
  String pane = '',
}) {
  final scope = context.getInheritedWidgetOfExactType<AppScope>();
  if (scope == null) return;
  final backend = scope.backend;
  final agent = backend.workspace.agent(agentId);
  if (agent == null) return;
  if (openOverStage(context, path, agentId: agent.id)) return;
  final root = layoutOf(agent);
  // A later show in place of the oldest pane keeps the pane's id for
  // another file or page (Needs you came forward).
  final kept = pane.isEmpty ? null : find(root, pane);
  final shown = kept != null && kept.hasLeaf() && kept.leaf.path == path
      ? (root: root, paneId: pane)
      : open(root, path);
  final phone = context
      .getInheritedWidgetOfExactType<PhoneRoutesScope>()
      ?.routes;
  if (phone != null &&
      (identical(shown.root, root)
          ? phone.showPane(agent.id, shown.paneId)
          : phone.showFile(agent.id, path))) {
    return;
  }
  if (identical(shown.root, root)) {
    final key = 'pane:${agent.id}:${shown.paneId}';
    // Brought forward even with highlights off (an iPad's hidden pane);
    // it glows when they're on.
    backend.highlights.pointedAt.value = (keys: [key], at: DateTime.now());
    backend.highlights.glow(key, [agentColor(agent.color)]);
    return;
  }
  fireAndLog(backend.setLayout(agent.id, shown.root));
}
