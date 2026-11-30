import 'package:flutter/painting.dart' show TextRange;

import 'chats.dart' show chatTitle, chatsNewestFirst;
import 'explorer.dart' show projectById;
import 'forms.dart' show archivedProjectOf;
import 'pipe_timeline.dart' show pipeLiaison;
import 'protocol/factory/v1/factory.pb.dart';
import 'settings_search.dart' show SearchableSection;

/// What a search finds, by kind, in the order a tie between two equally
/// good matches is broken: an agent before anything else.
enum FoundKind { agent, project, pipe, chat, app, settings, needsYou }

/// Needs you's two places Search finds: what waits, and History.
const needsYouPlace = 'waiting';
const needsYouHistoryPlace = 'history';

/// How well something matched: the better the lower. Agents come first
/// within a tier, then what was opened most recently.
enum FoundTier {
  /// Its name or id is what was typed.
  exact,

  /// Its name, a word of it, or its id starts with what was typed.
  prefix,

  /// Its name or id holds what was typed.
  contains,

  /// Something else about it does: an agent's role, a pipe's liaison, a
  /// setting's other words.
  related,

  /// A word of its name, or an agent's id, is one letter off what was
  /// typed, four letters or more (a dictated name: "imporio" for Emporio).
  typo,
}

/// One thing a search found, and where it leads.
class Found {
  const Found({
    required this.kind,
    required this.id,
    required this.label,
    this.detail = '',
    this.shownId = '',
    this.marks = const [],
    this.detailMarks = const [],
    this.tier = FoundTier.exact,
    this.section = '',
    this.setting = '',
    this.item,
    this.also = const [],
  });

  final FoundKind kind;

  /// Which one: the agent's, project's, pipe's or chat's id; an app view as
  /// `app_id/view`; a Settings section's id.
  final String id;

  /// Its name, as shown.
  final String label;

  /// Under its name: an agent's role · project, else what kind it is
  /// ("Project", "Pipe", "Chat", "App", "Settings"), then, when another
  /// word of it was what matched, that word ("Settings · memory").
  final String detail;

  /// An agent's id, shown beside it ("tenet-8"); empty for the rest.
  final String shownId;

  /// Where [label] matched what was typed, to show it bold.
  final List<TextRange> marks;

  /// Where [detail] matched (an agent found by its role).
  final List<TextRange> detailMarks;

  final FoundTier tier;

  /// A Settings result's section and the setting or item in it (empty for
  /// the section itself), to open Settings at its row.
  final String section;
  final String setting;

  /// What it is: the [Agent], [Project], [Pipe], [Chat] or [AppInfo];
  /// null for Settings.
  final Object? item;

  /// What else finds it, after its name ([FoundTier.related]): an agent's
  /// role, a pipe's liaison's name, a setting's other words.
  final List<String> also;

  /// The key recents and recency use for it.
  String get key => placeKey(kind, id);

  @override
  bool operator ==(Object other) =>
      other is Found && other.kind == kind && other.id == id;

  @override
  int get hashCode => Object.hash(kind, id);

  @override
  String toString() => 'Found(${kind.name} $id "$label" ${tier.name})';
}

/// The key of a place: its kind and id.
String placeKey(FoundKind kind, String id) => '${kind.name}:$id';

/// Found things of one kind, under its heading.
class FoundGroup {
  const FoundGroup(this.kind, this.found);

  final FoundKind kind;
  final List<Found> found;

  /// The heading: "Agents", "Projects", "Pipes", "Chats", "Apps",
  /// "Settings", "Needs you".
  String get title => switch (kind) {
    FoundKind.agent => 'Agents',
    FoundKind.project => 'Projects',
    FoundKind.pipe => 'Pipes',
    FoundKind.chat => 'Chats',
    FoundKind.app => 'Apps',
    FoundKind.settings => 'Settings',
    FoundKind.needsYou => 'Needs you',
  };
}

/// What [words] finds in [workspace] and in Settings' [settings] index:
/// agents by name, id and role, projects, pipes (by name, and by liaison),
/// chats by title, apps' views, and Settings' sections, settings and
/// items. Best first (see [FoundTier]); among equals agents first, then
/// the most recently opened ([openedMs], by [placeKey]), then by name.
/// Grouped by kind, the groups in the order of their best match. Nothing
/// is fetched: it reads only what the app shows already.
List<FoundGroup> findPlaces(
  Workspace workspace,
  String words, {
  List<SearchableSection> settings = const [],
  Map<String, int> openedMs = const {},
}) {
  final query = _fold(words.trim().replaceAll(RegExp(r'\s+'), ' '));
  if (query.isEmpty) return const [];
  final found = <Found>[];
  for (final place in placesOf(workspace, settings: settings)) {
    if (_match(place, query) case final match?) found.add(match);
  }
  int recency(Found found) => openedMs[found.key] ?? 0;
  int compare(Found a, Found b) {
    if (a.tier != b.tier) return a.tier.index - b.tier.index;
    if (a.kind != b.kind) {
      if (a.kind == FoundKind.agent) return -1;
      if (b.kind == FoundKind.agent) return 1;
    }
    final recent = recency(b).compareTo(recency(a));
    if (recent != 0) return recent;
    final named = _fold(a.label).compareTo(_fold(b.label));
    if (named != 0) return named;
    final kinds = a.kind.index - b.kind.index;
    return kinds != 0 ? kinds : a.id.compareTo(b.id);
  }

  found.sort(compare);
  final groups = <FoundKind, List<Found>>{};
  for (final each in found) {
    groups.putIfAbsent(each.kind, () => []).add(each);
  }
  return [
    for (final MapEntry(:key, :value) in groups.entries) FoundGroup(key, value),
  ];
}

/// Everything a search can find in [workspace] and [settings], unmatched:
/// what a recent place is looked up in. Liaisons and the agents of
/// archived projects aren't among them, nor archived projects.
List<Found> placesOf(
  Workspace workspace, {
  List<SearchableSection> settings = const [],
}) {
  String projectName(String id) =>
      id.isEmpty ? '' : projectById(workspace, id)?.name ?? '';
  return [
    for (final agent in workspace.agents)
      if (agent.pipeId.isEmpty && archivedProjectOf(workspace, agent) == null)
        Found(
          kind: FoundKind.agent,
          id: agent.id,
          label: agent.name,
          detail: [
            agent.role,
            projectName(agent.projectId),
          ].where((part) => part.isNotEmpty).join(' · '),
          shownId: agent.id,
          item: agent,
          also: [agent.role],
        ),
    for (final project in workspace.projects)
      if (!project.archived)
        Found(
          kind: FoundKind.project,
          id: project.id,
          label: project.name,
          detail: 'Project',
          item: project,
        ),
    for (final pipe in workspace.pipes)
      Found(
        kind: FoundKind.pipe,
        id: pipe.id,
        label: pipe.name,
        detail: 'Pipe',
        item: pipe,
        also: [?pipeLiaison(workspace, pipe)?.name],
      ),
    for (final chat in chatsNewestFirst(workspace))
      Found(
        kind: FoundKind.chat,
        id: chat.id,
        label: chatTitle(chat),
        detail: 'Chat',
        item: chat,
      ),
    for (final app in workspace.apps)
      for (final view in app.views)
        Found(
          kind: FoundKind.app,
          id: '${app.id}/${view.id}',
          label: app.views.length == 1 || view.title.isEmpty
              ? app.name
              : view.title,
          detail: 'App',
          item: app,
        ),
    const Found(
      kind: FoundKind.needsYou,
      id: needsYouPlace,
      label: 'Needs you',
    ),
    const Found(
      kind: FoundKind.needsYou,
      id: needsYouHistoryPlace,
      label: 'History',
      detail: 'Needs you',
    ),
    for (final section in settings) ...[
      Found(
        kind: FoundKind.settings,
        id: section.id,
        label: section.title,
        detail: 'Settings',
        section: section.id,
        also: section.words,
      ),
      for (final entry in [...section.entries, ...section.items])
        if (entry.id.isNotEmpty)
          Found(
            kind: FoundKind.settings,
            id: '${section.id}#${entry.id}',
            label: entry.label,
            detail: 'Settings › ${section.title}',
            section: section.id,
            setting: entry.id,
            also: entry.words,
          ),
    ],
  ];
}

/// The places [recent] names ([placeKey]s), newest first, as [placesOf]
/// has them: those no longer there (deleted, archived, never shown here)
/// are left out.
List<Found> recentPlaces(
  Workspace workspace,
  List<String> recent, {
  List<SearchableSection> settings = const [],
}) {
  final places = {
    for (final place in placesOf(workspace, settings: settings))
      place.key: place,
  };
  return [for (final key in recent) ?places[key]];
}

/// [place] matched against [query] (folded), or null when it doesn't
/// match at all.
Found? _match(Found place, String query) {
  final label = _fold(place.label);
  final id = _fold(place.kind == FoundKind.agent ? place.id : '');
  Found matched(
    FoundTier tier, {
    List<TextRange> marks = const [],
    List<TextRange> detailMarks = const [],
    String? detail,
  }) => Found(
    kind: place.kind,
    id: place.id,
    label: place.label,
    detail: detail ?? place.detail,
    shownId: place.shownId,
    marks: marks,
    detailMarks: detailMarks,
    tier: tier,
    section: place.section,
    setting: place.setting,
    item: place.item,
    also: place.also,
  );
  TextRange at(int start) => TextRange(start: start, end: start + query.length);

  if (label == query || (id.isNotEmpty && id == query)) {
    return matched(FoundTier.exact, marks: label == query ? [at(0)] : const []);
  }
  if (label.startsWith(query) || (id.isNotEmpty && id.startsWith(query))) {
    return matched(
      FoundTier.prefix,
      marks: label.startsWith(query) ? [at(0)] : const [],
    );
  }
  if (_wordStart(label, query) case final start?) {
    return matched(FoundTier.prefix, marks: [at(start)]);
  }
  final within = label.indexOf(query);
  if (within >= 0) return matched(FoundTier.contains, marks: [at(within)]);
  if (id.isNotEmpty && id.contains(query)) return matched(FoundTier.contains);
  for (final related in place.also) {
    final folded = _fold(related);
    // A letter or two finds a word by its start only, not anywhere in it.
    final start = query.length < 3
        ? (folded.startsWith(query) ? 0 : _wordStart(folded, query) ?? -1)
        : folded.indexOf(query);
    if (start < 0) continue;
    // An agent's role is in its line: shown bold there.
    if (place.kind == FoundKind.agent) {
      final inDetail = _fold(place.detail).indexOf(folded);
      return matched(
        FoundTier.related,
        detailMarks: inDetail >= 0 ? [at(inDetail + start)] : const [],
      );
    }
    // Anything else says the word that found it after its line, so no row
    // shows without why: "Settings › Resources · memory".
    final detail = '${place.detail} · $related';
    return matched(
      FoundTier.related,
      detail: detail,
      detailMarks: [at(detail.length - related.length + start)],
    );
  }
  if (query.length >= 4 &&
      (_oneOff(label, query) || (id.isNotEmpty && _withinOne(id, query)))) {
    return matched(FoundTier.typo);
  }
  return null;
}

/// Where a word of [text] (after a space, a dash or other punctuation)
/// starts with [query]; null when none does.
int? _wordStart(String text, String query) {
  for (var i = 1; i < text.length; i++) {
    if (!_isWordChar(text.codeUnitAt(i - 1)) &&
        _isWordChar(text.codeUnitAt(i)) &&
        text.startsWith(query, i)) {
      return i;
    }
  }
  return null;
}

bool _isWordChar(int unit) =>
    (unit >= 0x30 && unit <= 0x39) ||
    (unit >= 0x61 && unit <= 0x7a) ||
    unit > 0x7f;

/// Whether a word of [text], or its start as long as [query], is one
/// letter off [query]: one changed, added, dropped, or two swapped.
bool _oneOff(String text, String query) {
  for (final word in text.split(RegExp(r'[^a-z0-9\u0080-\uffff]+'))) {
    if (word.length < query.length - 1) continue;
    for (final length in {query.length - 1, query.length, query.length + 1}) {
      if (length > word.length || length < 1) continue;
      if (_withinOne(word.substring(0, length), query)) return true;
    }
  }
  return false;
}

/// Damerau–Levenshtein distance of [a] and [b] at most 1.
bool _withinOne(String a, String b) {
  if (a == b) return true;
  if ((a.length - b.length).abs() > 1) return false;
  var i = 0;
  while (i < a.length && i < b.length && a[i] == b[i]) {
    i++;
  }
  if (a.length == b.length) {
    // One changed, or two side by side swapped.
    if (a.substring(i + 1) == b.substring(i + 1)) return true;
    return i + 1 < a.length &&
        a[i] == b[i + 1] &&
        a[i + 1] == b[i] &&
        a.substring(i + 2) == b.substring(i + 2);
  }
  // One added or dropped.
  final (long, short) = a.length > b.length ? (a, b) : (b, a);
  return long.substring(i + 1) == short.substring(i);
}

/// [text] lowercased, with accents dropped letter for letter, so its
/// offsets are the shown text's.
String _fold(String text) {
  final lower = text.toLowerCase();
  final out = StringBuffer();
  for (final rune in lower.runes) {
    final char = String.fromCharCode(rune);
    final plain = _plain[char];
    out.write(plain ?? char);
  }
  return out.toString();
}

const _plain = {
  'à': 'a', 'á': 'a', 'â': 'a', 'ã': 'a', 'ä': 'a', 'å': 'a', //
  'ç': 'c', 'è': 'e', 'é': 'e', 'ê': 'e', 'ë': 'e', //
  'ì': 'i', 'í': 'i', 'î': 'i', 'ï': 'i', 'ñ': 'n', //
  'ò': 'o', 'ó': 'o', 'ô': 'o', 'õ': 'o', 'ö': 'o', 'ø': 'o', //
  'ù': 'u', 'ú': 'u', 'û': 'u', 'ü': 'u', 'ý': 'y', 'ÿ': 'y', //
};
