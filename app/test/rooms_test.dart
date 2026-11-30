// Groups: the person's rooms on the Claktory that hosts them, read from
// the host and followed live, on a Mac (a sidebar section under Chats, a
// group in the main pane) and a phone (the menu's section, a group a page
// of its own).
import 'dart:async';

import 'package:factory_app/backend.dart' show Backend;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart' hide Rooms;
import 'package:factory_app/rooms/room_client.dart';
import 'package:factory_app/rooms/rooms.dart';
import 'package:factory_app/rooms/rooms_view.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'harness.dart';

const _ana = 'person:ana';
const _bob = 'person:bob';
const _carol = 'person:carol';

/// A host with rooms in memory, answering as 13-rooms.md says, as Ana.
class FakeHost implements RoomLink {
  FakeHost({this.you = _ana, this.mayCreate = true});

  final String you;
  bool mayCreate;
  final names = {
    _ana: {'name': 'Ana', 'email': 'ana@acme.test'},
    _bob: {'name': 'Bob', 'email': 'bob@acme.test'},
    _carol: {'name': 'Carol', 'email': 'carol@acme.test'},
  };

  /// Room id → its name, members (principal → admin) and messages.
  final rooms =
      <
        String,
        ({String name, Map<String, bool> members, List<RoomJson> messages})
      >{};
  final seen = <String, int>{};
  final calls = <(String, RoomJson)>[];
  final _follows = <StreamController<RoomJson>>[];
  final _postIds = <String, int>{};

  /// Who may be made an admin: who can make groups on the host.
  final mayRun = {_ana, _bob};

  /// Refusals to give: method → code, once each.
  final refuse = <String, String>{};

  void addRoom(
    String id,
    String name,
    Map<String, bool> members, [
    List<String> texts = const [],
  ]) {
    rooms[id] = (name: name, members: members, messages: []);
    for (final text in texts) {
      _post(
        id,
        members.keys.firstWhere((who) => who != you, orElse: () => you),
        text,
      );
    }
  }

  RoomJson _post(String room, String from, String text, [String? id]) {
    final messages = rooms[room]!.messages;
    final message = {
      'seq': messages.length + 1,
      'id': id ?? 'm${messages.length + 1}',
      'from': from,
      'at': DateTime(2026, 12, 1, 9, messages.length).millisecondsSinceEpoch,
      'text': text,
      'reply_to': null,
    };
    messages.add(message);
    return message;
  }

  /// Someone else posts: followers get it.
  void says(String room, String from, String text) {
    final message = _post(room, from, text);
    send({'room': room, 'message': message});
  }

  void send(RoomJson frame) {
    for (final follow in _follows) {
      if (!follow.isClosed) follow.add(frame);
    }
  }

  /// The follow breaks, as when the connection drops.
  void breakFollows() {
    for (final follow in [..._follows]) {
      follow.addError(const RoomRefusal(RoomRefusal.unreachable));
      unawaited(follow.close());
    }
    _follows.clear();
  }

  int get following => _follows.where((f) => !f.isClosed).length;

  Map<String, Object?> _people(Iterable<String> who) => {
    for (final each in who) each: names[each] ?? {'name': '', 'email': ''},
  };

  @override
  Future<RoomJson> call(String method, RoomJson body) async {
    calls.add((method, body));
    await Future<void>.delayed(Duration.zero);
    if (refuse.remove(method) case final code?) throw RoomRefusal(code);
    final room = body['room'] as String?;
    final known = room == null ? null : rooms[room];
    if (room != null && (known == null || !known.members.containsKey(you))) {
      throw const RoomRefusal('no_room');
    }
    switch (method) {
      case 'room.list':
        final mine = rooms.entries.where(
          (e) => e.value.members.containsKey(you),
        );
        return {
          'you': you,
          'may': [if (mayCreate) 'create'],
          'rooms': [
            for (final e in mine)
              {
                'id': e.key,
                'name': e.value.name,
                'kind': 'group',
                'last': e.value.messages.length,
                'seen': seen[e.key] ?? 0,
                'members': e.value.members.length,
              },
          ],
          'people': _people({for (final e in mine) ...e.value.members.keys}),
        };
      case 'room.read':
        var messages = [...known!.messages];
        if (body['after'] case final int after) {
          messages = messages.where((m) => (m['seq'] as int) > after).toList();
        }
        if (body['before'] case final int before) {
          messages = messages.where((m) => (m['seq'] as int) < before).toList();
        }
        final limit = body['limit'] as int? ?? 200;
        if (messages.length > limit) {
          messages = body['after'] != null
              ? messages.take(limit).toList()
              : messages.sublist(messages.length - limit);
        }
        return {
          'messages': messages,
          'members': [
            for (final e in known.members.entries)
              {
                'who': e.key,
                'bundle': e.value ? 'room_admin' : 'room_member',
                'may_admin': mayRun.contains(e.key),
              },
          ],
          'manage': known.members[you] ?? false,
          'people': _people({
            ...known.members.keys,
            for (final m in messages) m['from'] as String,
          }),
        };
      case 'room.seen':
        seen[room!] = body['seq'] as int;
        return {};
      case 'room.post':
        final id = body['id'] as String;
        final seq = _postIds[id] ??=
            (_post(room!, you, body['text'] as String, id)['seq'] as int);
        final message = known!.messages[seq - 1];
        send({'room': room, 'message': message});
        return {'seq': seq, 'at': message['at']};
      case 'room.create':
        final id = 'r${rooms.length + 1}';
        rooms[id] = (
          name: body['name'] as String,
          members: {
            you: true,
            for (final who in body['members'] as List) who as String: false,
          },
          messages: [],
        );
        return {'room': id};
      case 'room.members':
        for (final add in body['add'] as List) {
          final each = add as RoomJson;
          final admin = each['bundle'] == 'room_admin';
          if (admin && !mayRun.contains(each['who'])) {
            throw const RoomRefusal('not_granted');
          }
          known!.members[each['who'] as String] = admin;
        }
        for (final who in body['remove'] as List) {
          known!.members.remove(who);
        }
        return {};
      case 'room.leave':
        known!.members.remove(you);
        return {};
      case 'room.people':
        final query = (body['query'] as String? ?? '').toLowerCase();
        return {
          'people': [
            for (final e in names.entries)
              if (query.isEmpty ||
                  e.value['name']!.toLowerCase().contains(query))
                {'who': e.key, ...e.value},
          ],
        };
    }
    throw const RoomRefusal('bad_request');
  }

  @override
  RoomFollow follow(Object rooms) {
    calls.add(('room.follow', {'rooms': rooms}));
    final out = StreamController<RoomJson>();
    _follows.add(out);
    out.add({
      'following': [
        for (final e in this.rooms.entries)
          if (e.value.members.containsKey(you)) e.key,
      ],
    });
    return RoomFollow(out.stream, () async {
      _follows.remove(out);
      await out.close();
    });
  }
}

Workspace _workspace() => Workspace(
  agents: [Agent(id: 'rivet', name: 'Rivet', modelAvailable: true)],
  selectedAgentId: 'rivet',
);

Future<FakeHost> _hosted(WidgetTester tester, FakeHost host) async {
  roomLinkFor = (Backend _) => host;
  addTearDown(() => roomLinkFor = (_) => null);
  return host;
}

Future<Harness> _mac(WidgetTester tester, FakeHost host) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  await _hosted(tester, host);
  final harness = Harness(_workspace());
  await harness.show(tester, size: const Size(1200, 900));
  await pumpFrames(tester);
  return harness;
}

Future<Harness> _phone(WidgetTester tester, FakeHost host) async {
  debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
  addTearDown(() => debugDefaultTargetPlatformOverride = null);
  await _hosted(tester, host);
  final harness = Harness(_workspace());
  await harness.show(tester, size: const Size(390, 844));
  await pumpFrames(tester);
  return harness;
}

Finder _row(String id) => find.byKey(ValueKey('room-row:$id'));

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  group('model', () {
    test('the list counts what came after the seen mark, and a message '
        'followed live counts too', () async {
      final host = FakeHost()
        ..addRoom(
          'r1',
          'Design team',
          {_ana: true, _bob: false},
          ['Hi', 'Morning'],
        )
        ..seen['r1'] = 1;
      final rooms = Rooms(host);
      addTearDown(rooms.dispose);
      await rooms.start();
      await Future<void>.delayed(Duration.zero);
      expect(rooms.you, _ana);
      expect(rooms.mayCreate, isTrue);
      expect(rooms.room('r1')!.unread, 1);
      host.says('r1', _bob, 'Lunch?');
      await Future<void>.delayed(Duration.zero);
      expect(rooms.room('r1')!.unread, 2);
      expect(rooms.unread, 2);
    });

    test('a room watched marks what arrives seen, at the host too', () async {
      final host = FakeHost()
        ..addRoom('r1', 'Design team', {_ana: true, _bob: false}, ['Hi']);
      final rooms = Rooms(host);
      addTearDown(rooms.dispose);
      await rooms.start();
      final thread = rooms.thread('r1')..watching = true;
      await thread.load();
      expect(host.seen['r1'], 1);
      expect(rooms.room('r1')!.unread, 0);
      host.says('r1', _bob, 'Lunch?');
      await Future<void>.delayed(Duration.zero);
      await Future<void>.delayed(Duration.zero);
      expect(thread.messages.map((m) => m.text), ['Hi', 'Lunch?']);
      expect(host.seen['r1'], 2);
      expect(rooms.room('r1')!.unread, 0);
      thread.release();
    });

    test('after the follow breaks, an open room catches up from its newest '
        'with nothing twice, and the follow starts again', () async {
      final host = FakeHost()
        ..addRoom('r1', 'Design team', {_ana: true, _bob: false}, ['Hi']);
      final rooms = Rooms(host);
      addTearDown(rooms.dispose);
      await rooms.start();
      final thread = rooms.thread('r1')..watching = true;
      await thread.load();
      host.breakFollows();
      // Said while nothing followed: only a read brings them.
      host.says('r1', _bob, 'One');
      host.says('r1', _bob, 'Two');
      await Future<void>.delayed(const Duration(milliseconds: 1500));
      expect(host.following, 1);
      expect(host.calls.where((c) => c.$1 == 'room.read').last.$2['after'], 1);
      expect(thread.messages.map((m) => m.text), ['Hi', 'One', 'Two']);
      thread.release();
    });

    test('a post sent again after it was lost keeps its id, so the host makes '
        'one message', () async {
      final host = FakeHost()
        ..addRoom('r1', 'Design team', {_ana: true, _bob: false});
      final rooms = Rooms(host);
      addTearDown(rooms.dispose);
      await rooms.start();
      final thread = rooms.thread('r1');
      await thread.load();
      host.refuse['room.post'] = RoomRefusal.unreachable;
      await thread.post('Hello');
      expect(thread.outgoing.single.problem?.code, RoomRefusal.unreachable);
      final id = thread.outgoing.single.id;
      await thread.retry(thread.outgoing.single);
      expect(thread.outgoing, isEmpty);
      expect(thread.messages.single.text, 'Hello');
      final posts = host.calls
          .where((c) => c.$1 == 'room.post')
          .map((c) => c.$2['id']);
      expect(posts, [id, id]);
      thread.release();
    });

    test('a room gone from the follow leaves the list and says why in the '
        'room', () async {
      final host = FakeHost()
        ..addRoom('r1', 'Design team', {_ana: false, _bob: true});
      final rooms = Rooms(host);
      addTearDown(rooms.dispose);
      await rooms.start();
      final thread = rooms.thread('r1');
      await thread.load();
      host.send({'room': 'r1', 'gone': true});
      await Future<void>.delayed(Duration.zero);
      expect(rooms.rooms, isEmpty);
      expect(thread.gone, isTrue);
      expect(
        roomProblemText(thread.problem!),
        "You're no longer in this group. It was deleted, or you were removed.",
      );
      thread.release();
    });
  });

  testWidgets('without a rooms host, the sidebar has no Groups', (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final harness = Harness(_workspace());
    await harness.show(tester, size: const Size(1200, 900));
    await pumpFrames(tester);
    expect(find.text('Groups'), findsNothing);
  });

  testWidgets('on a Mac, Groups sits under Chats with what is new, and a '
      'group opens in the main pane, its senders named once a run, seen '
      'once its newest shows', (tester) async {
    final host = FakeHost()
      ..addRoom(
        'r1',
        'Design team',
        {_ana: true, _bob: false, _carol: false},
        ['Hi all', 'Draft is up'],
      );
    await _mac(tester, host);
    expect(find.text('Groups'), findsOneWidget);
    expect(
      tester.getTopLeft(find.text('Groups')).dy,
      greaterThan(tester.getTopLeft(find.text('Chats')).dy),
    );
    expect(
      find.bySemanticsLabel('Design team, 2 new messages'),
      findsOneWidget,
    );
    await tester.tap(_row('r1'));
    await pumpFrames(tester);
    expect(find.text('Draft is up'), findsOneWidget);
    expect(find.text('Bob'), findsOneWidget);
    expect(find.text('Design team · 3 people'), findsOneWidget);
    expect(find.text('New'), findsOneWidget);
    expect(host.seen['r1'], 2);
    expect(find.bySemanticsLabel('Design team'), findsOneWidget);
    await tester.enterText(find.bySemanticsLabel('Message').last, 'On it');
    await tester.pump();
    await tester.tap(find.text('Send'));
    await pumpFrames(tester);
    expect(find.text('On it'), findsOneWidget);
    expect(host.rooms['r1']!.messages.last['text'], 'On it');
  });

  testWidgets('changes in who is in a group show as quiet lines, one the '
      'organization made with no actor', (tester) async {
    final host = FakeHost()
      ..addRoom('r1', 'Design team', {_ana: false, _bob: true, _carol: false});
    host.rooms['r1']!.messages.addAll([
      {
        'seq': 1,
        'id': 'e1',
        'from': _bob,
        'at': 1,
        'text': '',
        'event': 'created',
        'who': [_bob],
      },
      {
        'seq': 2,
        'id': 'e2',
        'from': _bob,
        'at': 2,
        'text': '',
        'event': 'added',
        'who': [_ana],
      },
      {
        'seq': 3,
        'id': 'e3',
        'from': _bob,
        'at': 3,
        'text': '',
        'event': 'added',
        'who': [_carol],
      },
      {
        'seq': 4,
        'id': 'e4',
        'from': _carol,
        'at': 4,
        'text': '',
        'event': 'left',
        'who': <String>[],
      },
      // The organization no longer lists Dan: no actor, and a name the host
      // no longer knows.
      {
        'seq': 5,
        'id': 'e5',
        'from': 'org:acme-key',
        'at': 5,
        'text': '',
        'event': 'removed',
        'who': ['person:dan@acme.test@org.acme-key'],
      },
    ]);
    host.seen['r1'] = 5;
    await _mac(tester, host);
    await tester.tap(_row('r1'));
    await pumpFrames(tester);
    expect(find.text('Bob made Design team'), findsOneWidget);
    expect(find.text('Bob added you'), findsOneWidget);
    expect(find.text('Bob added Carol'), findsOneWidget);
    expect(find.text('Carol left'), findsOneWidget);
    expect(
      find.text(
        'dan@acme.test left Design team: dan@acme.test is no longer in your '
        'organization.',
      ),
      findsOneWidget,
    );
    expect(find.textContaining('Someone'), findsNothing);
  });

  testWidgets('New group makes a group with the people ticked, you fixed as '
      'its admin, and opens it with the cursor in its box', (tester) async {
    final host = FakeHost();
    await _mac(tester, host);
    expect(find.text('No groups yet.'), findsOneWidget);
    await tester.tap(find.bySemanticsLabel('New group').first);
    await pumpFrames(tester);
    expect(
      find.bySemanticsLabel('Ana (you), ana@acme.test, Admin'),
      findsOneWidget,
    );
    await tester.enterText(find.bySemanticsLabel('Name').last, 'Launch');
    await tester.pump();
    expect(find.text('0 people chosen'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('room-pick:$_bob')));
    await tester.pump();
    expect(find.text('1 person chosen'), findsOneWidget);
    await tester.tap(find.text('Create'));
    await pumpFrames(tester);
    expect(host.rooms.values.single.name, 'Launch');
    expect(host.rooms.values.single.members.keys, {_ana, _bob});
    expect(find.text('No messages in Launch yet.'), findsOneWidget);
    expect(_row('r1'), findsOneWidget);
    final box = tester.widget<EditableText>(
      find.descendant(
        of: find.bySemanticsLabel('Message').last,
        matching: find.byType(EditableText),
      ),
    );
    expect(box.focusNode.hasFocus, isTrue);
  });

  testWidgets('without room.create there is no New group, and the empty '
      'list says how groups come', (tester) async {
    final host = FakeHost(mayCreate: false);
    await _mac(tester, host);
    expect(find.bySemanticsLabel('New group'), findsNothing);
    expect(
      find.text('No groups yet. When someone adds you to one, it shows here.'),
      findsOneWidget,
    );
  });

  testWidgets('Members marks admins; an admin adds people and makes one an '
      'admin, and Leave group… asks first, then the group leaves the list', (
    tester,
  ) async {
    final host = FakeHost()
      ..addRoom('r1', 'Design team', {_ana: true, _bob: false});
    await _mac(tester, host);
    await tester.tap(_row('r1'));
    await pumpFrames(tester);
    await tester.tap(find.bySemanticsLabel('Members'));
    await pumpFrames(tester);
    expect(find.text('Ana (you)'), findsOneWidget);
    expect(find.text('Admin'), findsOneWidget);
    await tester.tap(find.text('Add people…'));
    await pumpFrames(tester);
    await tester.tap(find.byKey(const ValueKey('room-pick:$_carol')));
    await tester.pump();
    await tester.tap(find.text('Add'));
    await pumpFrames(tester);
    expect(host.rooms['r1']!.members.keys, contains(_carol));
    expect(find.byKey(const ValueKey('room-member:$_carol')), findsOneWidget);
    // The only admin, with others in it: told to choose one first.
    await tester.tap(find.text('Leave group…'));
    await pumpFrames(tester);
    expect(find.text("You're the only admin of Design team"), findsOneWidget);
    await tester.tap(find.text('Cancel').last);
    await pumpFrames(tester);
    await tester.tap(find.byKey(const ValueKey('room-member:$_bob')));
    await pumpFrames(tester);
    await tester.tap(find.text('Make admin'));
    await pumpFrames(tester);
    expect(host.rooms['r1']!.members[_bob], isTrue);
    await tester.tap(find.text('Leave group…'));
    await pumpFrames(tester);
    expect(find.text('Leave Design team?'), findsOneWidget);
    await tester.tap(find.text('Leave'));
    await pumpFrames(tester);
    expect(host.rooms['r1']!.members.keys, isNot(contains(_ana)));
    expect(_row('r1'), findsNothing);
  });

  testWidgets('only people who can make groups are offered as admins; with '
      'none of them in it, the only admin is told what to do instead', (
    tester,
  ) async {
    final host = FakeHost()
      ..addRoom('r1', 'Design team', {_ana: true, _carol: false});
    await _mac(tester, host);
    await tester.tap(_row('r1'));
    await pumpFrames(tester);
    await tester.tap(find.bySemanticsLabel('Members'));
    await pumpFrames(tester);
    await tester.tap(find.byKey(const ValueKey('room-member:$_carol')));
    await pumpFrames(tester);
    expect(find.text('Make admin'), findsNothing);
    expect(find.text('Remove from group…'), findsOneWidget);
    await tester.tapAt(const Offset(5, 5));
    await pumpFrames(tester);
    await tester.tap(find.text('Leave group…'));
    await pumpFrames(tester);
    expect(
      find.text(
        'Only people who can make groups can be admins of one. Remove the '
        'others first, or ask someone who can make groups to join.',
      ),
      findsOneWidget,
    );
    expect(find.text('Choose an admin…'), findsNothing);
    expect(host.rooms['r1']!.members.keys, contains(_ana));
  });

  testWidgets("on a phone, the menu's Groups opens a group as a page with "
      'Back, and its box sends', (tester) async {
    final host = FakeHost()
      ..addRoom('r1', 'Design team', {_ana: true, _bob: false}, ['Hi all']);
    await _phone(tester, host);
    await tester.tap(find.bySemanticsLabel('Menu'));
    await pumpFrames(tester);
    await tester.tap(_row('r1'));
    await pumpFrames(tester);
    expect(find.text('Hi all'), findsOneWidget);
    expect(find.text('2 people'), findsOneWidget);
    await tester.enterText(
      find.bySemanticsLabel('Message').last,
      'Hello from my phone',
    );
    await tester.pump();
    await tester.tap(find.bySemanticsLabel('Send').last);
    await pumpFrames(tester);
    expect(host.rooms['r1']!.messages.last['text'], 'Hello from my phone');
  });

  testWidgets('a group opened with much unread lands on New, and counts as '
      'seen only once its newest has been scrolled to', (tester) async {
    final host = FakeHost()
      ..addRoom(
        'r1',
        'Design team',
        {_ana: true, _bob: false},
        [for (var i = 1; i <= 60; i++) 'Message $i'],
      )
      ..seen['r1'] = 10;
    await _mac(tester, host);
    await tester.tap(_row('r1'));
    await pumpFrames(tester);
    expect(find.text('New'), findsOneWidget);
    expect(find.text('Message 11').hitTestable(), findsOneWidget);
    expect(find.text('Message 60').hitTestable(), findsNothing);
    expect(host.seen['r1'], 10);
    await tester.drag(find.text('Message 11'), const Offset(0, -4000));
    await pumpFrames(tester);
    expect(find.text('Message 60').hitTestable(), findsOneWidget);
    expect(host.seen['r1'], 60);
  });

  testWidgets('given only the message app, Groups is the whole app: the '
      'sidebar holds only it and a group chosen there fills the rest', (
    tester,
  ) async {
    messageAppOnlyFor = (_) => true;
    addTearDown(() => messageAppOnlyFor = (_) => false);
    final host = FakeHost(mayCreate: false)
      ..addRoom('r1', 'Design team', {_ana: false, _bob: true}, ['Hi']);
    await _mac(tester, host);
    expect(find.text('Projects'), findsNothing);
    expect(find.text('Chats'), findsNothing);
    expect(find.text('Choose a group.'), findsOneWidget);
    await tester.tap(_row('r1'));
    await pumpFrames(tester);
    expect(find.text('Design team · 2 people'), findsOneWidget);
  });

  testWidgets('given only the message app on a phone, the app opens on '
      'Groups, with Menu', (tester) async {
    messageAppOnlyFor = (_) => true;
    addTearDown(() => messageAppOnlyFor = (_) => false);
    final host = FakeHost(mayCreate: false)
      ..addRoom('r1', 'Design team', {_ana: false, _bob: true}, ['Hi']);
    await _phone(tester, host);
    expect(find.byKey(const ValueKey('room-full:r1')), findsOneWidget);
    expect(find.bySemanticsLabel('Menu'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('room-full:r1')));
    await pumpFrames(tester);
    expect(find.text('Hi'), findsOneWidget);
  });
}
