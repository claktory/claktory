// Search's matcher: one ranking over the workspace and Settings' index, as
// the search box, the iPad's and the phone's drawer list it.
import 'package:factory_app/places_search.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/settings_search.dart';
import 'package:flutter/painting.dart' show TextRange;
import 'package:flutter_test/flutter_test.dart';

Agent _agent(String id, String name, {String role = '', String project = ''}) =>
    Agent(id: id, name: name, role: role, projectId: project);

Workspace _workspace() => Workspace(
  projects: [
    Project(id: 'p1', name: 'Claktory'),
    Project(id: 'p2', name: 'Bakery Website'),
    Project(id: 'p3', name: 'Old things', archived: true),
  ],
  agents: [
    _agent('rivet', 'Rivet', role: 'Admin'),
    _agent('tenet-8', 'Emporio', role: 'Tenet 8', project: 'p1'),
    _agent('fugo', 'Fugo', role: 'Security', project: 'p1'),
    _agent('diego', 'Diego', role: 'Org Security', project: 'p1'),
    _agent('writer', 'Ines', role: 'Writer', project: 'p2'),
    _agent('researcher', 'Ines', role: 'Researcher', project: 'p1'),
    _agent('gone', 'Empty', project: 'p3'),
    Agent(id: 'kai', name: 'Kai', role: 'Liaison', pipeId: 'pipe1'),
  ],
  pipes: [Pipe(id: 'pipe1', name: 'Ana’s feedback', projectId: 'p1')],
  chats: [Chat(id: 'c1', title: 'Employee handbook draft')],
);

const _settings = [
  SearchableSection(
    id: 'secrets',
    title: 'Secrets',
    items: [SettingEntry('GITHUB_TOKEN', id: 'secret:GITHUB_TOKEN')],
  ),
  SearchableSection(id: 'security', title: 'Security'),
  SearchableSection(
    id: 'notifications',
    title: 'Notifications',
    entries: [
      SettingEntry('Quiet hours', id: 'quiet-hours', words: ['do not disturb']),
    ],
  ),
];

List<String> _labels(List<FoundGroup> groups) => [
  for (final group in groups)
    for (final found in group.found) found.label,
];

void main() {
  test('a name that starts with the words comes first, agents before the '
      'rest, groups in the order of their best', () {
    final groups = findPlaces(_workspace(), 'emp');
    expect(groups.map((group) => group.title), ['Agents', 'Chats']);
    expect(_labels(groups), ['Emporio', 'Employee handbook draft']);
    final emporio = groups.first.found.single;
    expect(emporio.detail, 'Tenet 8 · Claktory');
    expect(emporio.shownId, 'tenet-8');
    expect(emporio.marks, [const TextRange(start: 0, end: 3)]);
  });

  test('a word inside a name counts as its start, and the bold is there', () {
    final found = findPlaces(_workspace(), 'hand').single.found.single;
    expect(found.label, 'Employee handbook draft');
    expect(found.tier, FoundTier.prefix);
    expect(found.marks, [const TextRange(start: 9, end: 13)]);
  });

  test("an agent's id finds it", () {
    final found = findPlaces(_workspace(), 'tenet').first.found.first;
    expect(found.label, 'Emporio');
    expect(found.tier, FoundTier.prefix);
  });

  test('one letter off still finds a name of four letters or more', () {
    expect(_labels(findPlaces(_workspace(), 'imporio')), ['Emporio']);
    expect(_labels(findPlaces(_workspace(), 'emproio')), ['Emporio']);
    expect(findPlaces(_workspace(), 'xmp'), isEmpty, reason: 'too short');
  });

  test('names that repeat all show, told apart by role · project, the most '
      'recently opened first', () {
    final groups = findPlaces(
      _workspace(),
      'ines',
      openedMs: {placeKey(FoundKind.agent, 'researcher'): 5},
    );
    expect(
      [for (final found in groups.single.found) found.detail],
      ['Researcher · Claktory', 'Writer · Bakery Website'],
    );
  });

  test("recency breaks ties only: it never lifts a weaker match", () {
    final groups = findPlaces(
      _workspace(),
      'sec',
      settings: _settings,
      openedMs: {placeKey(FoundKind.agent, 'fugo'): 9},
    );
    // Two Settings sections start with it; the agents only have it in
    // their role.
    expect(groups.map((group) => group.title), ['Settings', 'Agents']);
    expect(_labels(groups), ['Secrets', 'Security', 'Fugo', 'Diego']);
    final fugo = groups.last.found.first;
    expect(fugo.tier, FoundTier.related);
    expect(fugo.detailMarks, [const TextRange(start: 0, end: 3)]);
    final diego = groups.last.found.last;
    expect(diego.detailMarks, [const TextRange(start: 4, end: 7)]);
  });

  test('a setting is found by its own words too, saying the word, and '
      'leads to its row', () {
    final found = findPlaces(
      _workspace(),
      'disturb',
      settings: _settings,
    ).single.found.single;
    expect(found.label, 'Quiet hours');
    expect(found.section, 'notifications');
    expect(found.setting, 'quiet-hours');
    expect(found.detail, 'Settings › Notifications · do not disturb');
    final mark = found.detailMarks.single;
    expect(mark.textInside(found.detail), 'disturb');
  });

  test('a letter or two finds a hidden word only by its start; one letter '
      'off is for four letters or more, in names and ids', () {
    expect(
      _labels(findPlaces(_workspace(), 'is', settings: _settings)),
      isNot(contains('Quiet hours')),
    );
    expect(
      _labels(findPlaces(_workspace(), 'do', settings: _settings)),
      contains('Quiet hours'),
    );
    expect(_labels(findPlaces(_workspace(), 'imporio')), ['Emporio']);
    expect(_labels(findPlaces(_workspace(), 'tenot-8')), ['Emporio']);
    // Fugo's role.
    expect(_labels(findPlaces(_workspace(), 'securty')), isEmpty);
  });

  test("a pipe is found by its liaison; a liaison and an archived project's "
      'agents never are', () {
    final groups = findPlaces(_workspace(), 'kai');
    expect(groups.single.kind, FoundKind.pipe);
    expect(_labels(findPlaces(_workspace(), 'empty')), isEmpty);
    expect(_labels(findPlaces(_workspace(), 'old things')), isEmpty);
  });

  test('accents and case are ignored', () {
    final workspace = _workspace()
      ..agents.add(_agent('noe', 'Noé', role: 'Designer'));
    expect(_labels(findPlaces(workspace, 'NOE')), ['Noé']);
  });

  test('recents are the places still there, newest first', () {
    final recent = recentPlaces(_workspace(), [
      placeKey(FoundKind.chat, 'c1'),
      placeKey(FoundKind.agent, 'deleted'),
      placeKey(FoundKind.settings, 'secrets'),
      placeKey(FoundKind.agent, 'rivet'),
    ], settings: _settings);
    expect(
      [for (final found in recent) found.label],
      ['Employee handbook draft', 'Secrets', 'Rivet'],
    );
  });
}
