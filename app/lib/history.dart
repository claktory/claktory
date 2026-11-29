import 'dart:async';

import 'package:flutter/foundation.dart';

import 'protocol/factory/v1/factory.pb.dart' show ViewNode;
import 'scope.dart' show AppPage;
import 'state.dart';

/// What the window shows, as far as Back and Forward go: the page, what's
/// selected, the panes beside the conversation, Settings' section, an app's
/// view filling the window and focus mode. Two places are the same when
/// they show the same things; [layout] is only what to put back.
@immutable
class Place {
  const Place({
    this.page = AppPage.agent,
    this.agent = '',
    this.chat = '',
    this.pipe = '',
    this.project = '',
    this.files = '',
    this.panes = '',
    this.layout,
    this.settings = '',
    this.app = '',
    this.view = '',
    this.focus = false,
  });

  final AppPage page;

  /// The selected agent, chat and pipe, by id.
  final String agent;
  final String chat;
  final String pipe;

  /// The focused project's id.
  final String project;

  /// The project whose Files show as a page of their own.
  final String files;

  /// What the agent's panes show, in a word ([layout] with no sizes).
  final String panes;

  /// The agent's panes as they were, to put back.
  final ViewNode? layout;

  /// The Settings section shown, while Settings shows.
  final String settings;

  /// The app whose [view] fills the window, by id.
  final String app;
  final String view;
  final bool focus;

  @override
  bool operator ==(Object other) =>
      other is Place &&
      other.page == page &&
      other.agent == agent &&
      other.chat == chat &&
      other.pipe == pipe &&
      other.project == project &&
      other.files == files &&
      other.panes == panes &&
      other.settings == settings &&
      other.app == app &&
      other.view == view &&
      other.focus == focus;

  @override
  int get hashCode => Object.hash(
    page,
    agent,
    chat,
    pipe,
    project,
    files,
    panes,
    settings,
    app,
    view,
    focus,
  );

  @override
  String toString() =>
      'Place($page, agent: $agent, chat: $chat, pipe: $pipe, '
      'project: $project, files: $files, panes: $panes, '
      'settings: $settings, app: $app/$view, focus: $focus)';
}

/// The window's places for [AgentHistory] to follow: what tells when the
/// place changes, what it is, whether one is still there, and how to go
/// back to one.
abstract interface class WindowPlaces {
  Listenable get changes;

  Place read();

  /// Whether what [place] shows is still there: an agent, chat, pipe,
  /// project or app deleted meanwhile is skipped.
  bool live(Place place);

  void restore(Place place);
}

class _Step {
  const _Step(this.place, {this.followed = false});

  final Place place;

  /// Reached by following a message from the place before.
  final bool followed;
}

/// Back and Forward, as in a browser, for this window only: in memory,
/// never kept or sent to the backend, like hover. A window that tells its
/// places ([watch]: a Mac's, Windows', Linux's or an iPad's) goes back
/// through every place it showed, however the person got there. Without
/// one (a phone, with its own Back), it goes back only through the agents
/// followed from messages, and picking anything starts over ([clear]).
class AgentHistory extends ChangeNotifier {
  AgentHistory({
    required this.workspace,
    required this.select,
    this.settleAfter = const Duration(milliseconds: 400),
  });

  final WorkspaceStore workspace;

  /// Shows an agent (SelectAgent).
  final void Function(String agentId) select;

  /// How long the place stays the same before it counts as one: what one
  /// pick changes (the page here, the selection once the backend says)
  /// is one step.
  final Duration settleAfter;

  final _back = <_Step>[];
  final _forward = <_Step>[];

  WindowPlaces? _places;
  _Step? _here;
  Timer? _settling;

  /// The next place counts as followed from a message.
  var _following = false;

  /// Going back or forward to this; the changes on the way aren't steps.
  Place? _restoring;
  DateTime? _restoringUntil;

  /// How long a step back waits for the window to get there (a remote
  /// Claktory's answers) before any change counts as the person's again.
  static const _restoreWait = Duration(seconds: 3);

  /// Follows [places] from now on: the window's.
  void watch(WindowPlaces places) {
    if (identical(places, _places)) return;
    _places?.changes.removeListener(_changed);
    _places = places..changes.addListener(_changed);
    _back.clear();
    _forward.clear();
    _here = workspace.received ? _Step(places.read()) : null;
    notifyListeners();
  }

  /// Stops following [places], when the window goes.
  void unwatch(WindowPlaces places) {
    if (!identical(places, _places)) return;
    places.changes.removeListener(_changed);
    _places = null;
    _settling?.cancel();
    _settling = null;
    _here = null;
    _back.clear();
    _forward.clear();
  }

  /// The agent Back returns to by a message followed, skipping any deleted
  /// meanwhile; null when there's none ("Back to Ana"). Still there while
  /// the window shows more beside the agent followed to (Settings, say).
  String? get back {
    if (_places != null) {
      final here = _here;
      if (here == null || !here.followed) return null;
      for (final step in _back.reversed) {
        if (!_live(step.place)) continue;
        if (step.place.agent != here.place.agent) {
          return step.place.agent.isEmpty ? null : step.place.agent;
        }
      }
      return null;
    }
    return _last(_back)?.place.agent;
  }

  /// The agent Forward goes to again, if any, without a window's places.
  String? get forward => _places == null ? _last(_forward)?.place.agent : null;

  /// Whether Back or Forward has somewhere to go.
  bool get canGoBack => _last(_back) != null;
  bool get canGoForward => _last(_forward) != null;

  _Step? _last(List<_Step> stack) {
    for (final step in stack.reversed) {
      if (_live(step.place)) return step;
    }
    return null;
  }

  bool _live(Place place) {
    final places = _places;
    if (places != null) return places.live(place);
    return workspace.agent(place.agent) != null;
  }

  /// Follows a link from [from]'s conversation to [to]'s.
  void follow(String from, String to) {
    if (from == to) return;
    if (_places != null) {
      _following = true;
      select(to);
      return;
    }
    _back.add(_Step(Place(agent: from)));
    _forward.clear();
    select(to);
    notifyListeners();
  }

  /// Back from where the window is ([current], the agent shown, where no
  /// window tells its places).
  void goBack([String current = '']) => _step(_back, _forward, current);

  /// Forward again.
  void goForward([String current = '']) => _step(_forward, _back, current);

  /// Back to the agent [back] names, from [current]'s conversation: past
  /// whatever the window showed beside [current] meanwhile.
  void goBackToAgent(String current) {
    if (_places == null) return goBack(current);
    _settleNow();
    while (_back.isNotEmpty) {
      final step = _back.last;
      if (_live(step.place) && step.place.agent != current) break;
      _back.removeLast();
      if (_live(step.place)) _forward.add(step);
    }
    goBack(current);
  }

  void _step(List<_Step> from, List<_Step> to, String current) {
    final places = _places;
    if (places == null) {
      while (from.isNotEmpty) {
        final step = from.removeLast();
        if (workspace.agent(step.place.agent) == null) continue;
        to.add(_Step(Place(agent: current)));
        select(step.place.agent);
        notifyListeners();
        return;
      }
      notifyListeners();
      return;
    }
    _settleNow();
    final here = _here;
    while (from.isNotEmpty) {
      final step = from.removeLast();
      if (!places.live(step.place)) continue;
      if (here != null) to.add(here);
      _here = step;
      _restoring = step.place;
      _restoringUntil = DateTime.now().add(_restoreWait);
      places.restore(step.place);
      notifyListeners();
      return;
    }
    notifyListeners();
  }

  void _changed() {
    _settling?.cancel();
    _settling = Timer(settleAfter, _settled);
  }

  /// A change still settling counts now: Back or Forward goes from it.
  void _settleNow() {
    if (_settling == null) return;
    _settling!.cancel();
    _settled();
  }

  void _settled() {
    _settling = null;
    final places = _places;
    if (places == null) return;
    // Until the workspace is here, the window shows nothing to go back to:
    // what it shows once it is starts the history.
    if (!workspace.received) {
      _here = null;
      return;
    }
    final now = places.read();
    final here = _here;
    final restoring = _restoring;
    if (restoring != null) {
      // On the way back: where it lands is the step's own place.
      if (now == restoring || DateTime.now().isAfter(_restoringUntil!)) {
        _restoring = null;
      }
      _here = _Step(now, followed: here?.followed ?? false);
      notifyListeners();
      return;
    }
    if (here == null || here.place == now) {
      // Only the panes' sizes, say: the same place, as it is now.
      _here = _Step(now, followed: here?.followed ?? false);
      _following = false;
      return;
    }
    _back.add(here);
    _forward.clear();
    _here = _Step(
      now,
      // More beside the agent followed to still came from the message.
      followed: _following || (here.followed && here.place.agent == now.agent),
    );
    _following = false;
    notifyListeners();
  }

  /// Back to plain viewing: the person picked something themselves. A
  /// window that tells its places keeps it as a step instead.
  void clear() {
    if (_places != null) return;
    if (_back.isEmpty && _forward.isEmpty) return;
    _back.clear();
    _forward.clear();
    notifyListeners();
  }

  @override
  void dispose() {
    _settling?.cancel();
    _places?.changes.removeListener(_changed);
    super.dispose();
  }
}
