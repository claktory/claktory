// The person's rooms as the host has them, read each time and followed
// live: nothing of them is kept on this device past the app's run but what
// the person types and hasn't sent.
import 'dart:async';
import 'dart:math';

import 'package:flutter/widgets.dart' show AppLifecycleListener;
import 'package:flutter/foundation.dart';

import 'room_client.dart';

/// Someone the host names: a principal (`person:…`), their name and email
/// from the organization's people document.
class RoomPerson {
  const RoomPerson({required this.who, this.name = '', this.email = ''});

  final String who;
  final String name;
  final String email;

  /// Their name; their email when they have none, as their principal
  /// carries it when the host no longer names them (gone from the
  /// organization's people).
  String get shown => name.isNotEmpty
      ? name
      : email.isNotEmpty
      ? email
      : emailOf(who) ?? 'Someone';

  /// The email an organization's person principal
  /// (`person:<email>@org.<key>`) is made of; null for any other.
  static String? emailOf(String who) {
    if (!who.startsWith('person:')) return null;
    final subject = who.substring(
      'person:'.length,
      max(7, who.lastIndexOf('@')),
    );
    return subject.contains('@') ? subject : null;
  }
}

enum RoomKind { two, group }

/// A room in the person's list.
class RoomSummary {
  const RoomSummary({
    required this.id,
    required this.name,
    required this.kind,
    required this.last,
    required this.seen,
    required this.members,
  });

  factory RoomSummary.fromJson(RoomJson json) => RoomSummary(
    id: _string(json['id']),
    name: _string(json['name']),
    kind: json['kind'] == 'two' ? RoomKind.two : RoomKind.group,
    last: _int(json['last']),
    seen: _int(json['seen']),
    members: _int(json['members']),
  );

  final String id;
  final String name;
  final RoomKind kind;
  final int last;
  final int seen;
  final int members;

  /// Messages after the person's seen mark.
  int get unread => max(0, last - seen);

  RoomSummary copyWith({String? name, int? last, int? seen, int? members}) =>
      RoomSummary(
        id: id,
        name: name ?? this.name,
        kind: kind,
        last: last ?? this.last,
        seen: seen ?? this.seen,
        members: members ?? this.members,
      );
}

class RoomMessage {
  const RoomMessage({
    required this.seq,
    required this.id,
    required this.from,
    required this.at,
    required this.text,
    this.replyTo,
    this.event = RoomEvent.none,
    this.who = const [],
  });

  factory RoomMessage.fromJson(RoomJson json) => RoomMessage(
    seq: _int(json['seq']),
    id: _string(json['id']),
    from: _string(json['from']),
    at: _int(json['at']),
    text: _string(json['text']),
    replyTo: json['reply_to'] is int ? json['reply_to'] as int : null,
    event: switch (json['event']) {
      'created' => RoomEvent.created,
      'added' => RoomEvent.added,
      'removed' => RoomEvent.removed,
      'left' => RoomEvent.left,
      'admin' => RoomEvent.admin,
      'member' => RoomEvent.member,
      _ => RoomEvent.none,
    },
    who: _strings(json['who']),
  );

  final int seq;
  final String id;
  final String from;

  /// The host's clock when it took the message, ms since 1970.
  final int at;
  final String text;
  final int? replyTo;

  /// A change in who's in it, said as a quiet line; [RoomEvent.none] for
  /// a message someone wrote.
  final RoomEvent event;

  /// Whom [event] is about.
  final List<String> who;
}

/// What a line in a room's history records besides people's messages:
/// [from] made it, added or removed [who], left, or made [who] an admin
/// or a member again.
enum RoomEvent { none, created, added, removed, left, admin, member }

class RoomMember {
  const RoomMember({
    required this.who,
    required this.admin,
    this.mayAdmin = false,
  });

  factory RoomMember.fromJson(RoomJson json) => RoomMember(
    who: _string(json['who']),
    admin: json['bundle'] == 'room_admin',
    mayAdmin: json['may_admin'] == true,
  );

  final String who;
  final bool admin;

  /// Whether they may be made an admin: the host lets only people who can
  /// make groups run one.
  final bool mayAdmin;
}

/// The most a message may hold, in characters, as the host checks.
const roomTextLimit = 10000;

/// The most a group's name may hold, in characters.
const roomNameLimit = 100;

/// What the list or a room can't do, in the person's words.
String roomProblemText(RoomRefusal refusal) => switch (refusal.code) {
  'no_room' =>
    "You're no longer in this group. It was deleted, or you were removed.",
  'too_many' => 'Too many messages in a minute. Wait a moment, then try again.',
  RoomRefusal.cantRun => 'Only people who can make groups can be admins.',
  'not_granted' => "Only this group's admins can do that.",
  'last_admin' =>
    'Make someone else an admin first, so the group still has one.',
  'bad_credentials' => "Groups aren't available on this device yet.",
  RoomRefusal.unreachable => "Can't reach your groups. Trying again…",
  _ => "Couldn't do that. Try again in a moment.",
};

/// The host can't be reached: "Can't reach Acme's messages. Trying
/// again…".
String unreachableText(Rooms rooms) => switch (rooms.org) {
  final org? => "Can't reach $org's messages. Trying again…",
  null => "Can't reach your groups. Trying again…",
};

/// The person's rooms: the list from `room.list`, kept current by one
/// follow of every room, which also feeds each open room's [RoomThread].
class Rooms extends ChangeNotifier {
  Rooms(this.link);

  final RoomLink link;

  /// The organization's name, for the words that name it ("Search people
  /// in Acme"); null where it isn't known.
  String? org;

  List<RoomSummary> rooms = const [];

  /// The person's own principal, as the host knows them.
  String you = '';

  /// Whether the person may make groups (`room.create` on the host).
  bool mayCreate = false;

  /// Everyone the host has named so far, by principal.
  final people = <String, RoomPerson>{};

  /// Whether the list came at least once.
  bool loaded = false;

  /// Why the list can't show now; null while it can.
  RoomRefusal? problem;

  RoomFollow? _follow;
  StreamSubscription<RoomJson>? _frames;
  Timer? _again;
  var _retry = const Duration(seconds: 1);
  var _disposed = false;
  final _threads = <String, RoomThread>{};

  /// Unsent drafts, by room, for this run of the app only.
  final drafts = <String, String>{};

  /// Messages waiting in every room.
  int get unread => rooms.fold(0, (sum, room) => sum + room.unread);

  RoomSummary? room(String id) =>
      rooms.where((room) => room.id == id).firstOrNull;

  /// The person [who] as the host named them.
  RoomPerson person(String who) => people[who] ?? RoomPerson(who: who);

  /// [room]'s name as the list shows it: a group's own, or for a room of
  /// two the other person.
  String title(RoomSummary room) {
    if (room.kind == RoomKind.group) return room.name;
    final other = _threads[room.id]?.members
        .where((member) => member.who != you)
        .firstOrNull;
    return other != null ? person(other.who).shown : room.name;
  }

  AppLifecycleListener? _lifecycle;

  /// Reads the list and follows every room, again after each break, and
  /// reads the list again whenever the app comes back.
  Future<void> start() async {
    _lifecycle = AppLifecycleListener(onResume: () => unawaited(refresh()));
    await refresh();
    _listen();
  }

  Future<void> refresh() async {
    try {
      final answer = await link.call('room.list', const {});
      if (_disposed) return;
      _takePeople(answer['people']);
      you = _string(answer['you']);
      mayCreate = _strings(answer['may']).contains('create');
      rooms = [
        for (final room in _objects(answer['rooms']))
          RoomSummary.fromJson(room),
      ]..sort((a, b) => b.last.compareTo(a.last));
      loaded = true;
      problem = null;
    } on RoomRefusal catch (refusal) {
      if (_disposed) return;
      problem = refusal;
    }
    notifyListeners();
  }

  void _listen() {
    if (_disposed) return;
    final follow = link.follow('*');
    _follow = follow;
    _frames = follow.frames.listen(
      _frame,
      onError: (Object error) => _broken(),
      onDone: _broken,
    );
  }

  void _frame(RoomJson frame) {
    _retry = const Duration(seconds: 1);
    if (frame.containsKey('following')) {
      if (problem != null) {
        problem = null;
        notifyListeners();
      }
      return;
    }
    final id = _string(frame['room']);
    final thread = _threads[id];
    // A room the person was just added to: the list says what it is.
    if (room(id) == null && !frame.containsKey('gone')) {
      unawaited(refresh());
    }
    if (frame['message'] case final RoomJson json) {
      final message = RoomMessage.fromJson(json);
      final known = room(id);
      if (known != null) {
        final mine = message.from == you;
        rooms = [
          known.copyWith(
            last: max(known.last, message.seq),
            seen: mine ? max(known.seen, message.seq) : known.seen,
          ),
          for (final room in rooms)
            if (room.id != id) room,
        ];
        notifyListeners();
      }
      thread?._take([message]);
    } else if (frame['members'] case final List<Object?> members) {
      final list = [
        for (final m in members.whereType<RoomJson>()) RoomMember.fromJson(m),
      ];
      if (room(id) case final known?) {
        rooms = [
          for (final room in rooms)
            room.id == id ? known.copyWith(members: list.length) : room,
        ];
        notifyListeners();
      }
      if (room(id) != null &&
          list.any((member) => !people.containsKey(member.who))) {
        unawaited(refresh());
      }
      thread?._members(list);
    } else if (frame.containsKey('seen')) {
      if (_string(frame['who']) == you) {
        final seq = _int(frame['seq']);
        rooms = [
          for (final room in rooms)
            room.id == id ? room.copyWith(seen: max(room.seen, seq)) : room,
        ];
        notifyListeners();
      }
    } else if (frame.containsKey('gone')) {
      rooms = [
        for (final room in rooms)
          if (room.id != id) room,
      ];
      notifyListeners();
      thread?._gone();
    }
  }

  void _broken() {
    _frames = null;
    _follow = null;
    if (_disposed) return;
    _again?.cancel();
    _again = Timer(_retry, () async {
      _retry = Duration(seconds: min(30, _retry.inSeconds * 2));
      await refresh();
      if (_disposed) return;
      for (final thread in _threads.values) {
        unawaited(thread.catchUp());
      }
      _listen();
    });
  }

  void _takePeople(Object? json) {
    if (json is! Map<String, Object?>) return;
    for (final MapEntry(:key, :value) in json.entries) {
      if (value is! RoomJson) continue;
      // The last name the group knew stays for someone the host no longer
      // names.
      people[key] = RoomPerson(
        who: key,
        name: _string(value['name']),
        email: _string(value['email']),
      );
    }
  }

  /// The room [id]'s thread while a view holds it; let go with
  /// [RoomThread.release].
  RoomThread thread(String id) {
    final thread = _threads[id] ??= RoomThread._(this, id);
    thread._holders++;
    return thread;
  }

  /// Makes a group named [name] with [members]; its id.
  Future<String> create(String name, List<String> members) async {
    final answer = await link.call('room.create', {
      'name': name,
      'members': members,
    });
    await refresh();
    return _string(answer['room']);
  }

  /// People the person can add, matching [query].
  Future<List<RoomPerson>> findPeople(String query) async {
    final answer = await link.call('room.people', {
      if (query.trim().isNotEmpty) 'query': query.trim(),
    });
    final found = [
      for (final each in _objects(answer['people']))
        RoomPerson(
          who: _string(each['who']),
          name: _string(each['name']),
          email: _string(each['email']),
        ),
    ];
    for (final person in found) {
      people.putIfAbsent(person.who, () => person);
    }
    return found;
  }

  Future<void> leave(String id) async {
    await link.call('room.leave', {'room': id});
    rooms = [
      for (final room in rooms)
        if (room.id != id) room,
    ];
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _lifecycle?.dispose();
    _again?.cancel();
    unawaited(_frames?.cancel());
    unawaited(_follow?.close());
    super.dispose();
  }
}

/// A message the person sent from here that the host hasn't taken yet,
/// or refused.
class RoomOutgoing {
  RoomOutgoing({required this.id, required this.text});

  /// The post's own id: sent again with it, the host answers the same
  /// message rather than making a second.
  final String id;
  final String text;
  RoomRefusal? problem;
}

/// One room's messages and members, read from the host and kept current
/// by [Rooms]' follow.
class RoomThread extends ChangeNotifier {
  RoomThread._(this.rooms, this.id);

  final Rooms rooms;
  final String id;
  var _holders = 0;

  final messages = <RoomMessage>[];
  List<RoomMember> members = const [];

  /// Whether the person manages it (`room_admin`, or the host's `owner`).
  bool manage = false;
  bool loaded = false;
  bool hasEarlier = false;

  /// Why it can't show or send now.
  RoomRefusal? problem;

  /// It isn't the person's any more: deleted, or they were removed.
  bool gone = false;

  /// Whether a view shows it now, so what arrives is seen.
  bool watching = false;

  final outgoing = <RoomOutgoing>[];

  static const _page = 50;

  RoomSummary? get summary => rooms.room(id);

  /// Reads its newest page, and marks it seen.
  Future<void> load() async {
    try {
      final answer = await rooms.link.call('room.read', {
        'room': id,
        'limit': _page,
      });
      final page = _read(answer);
      messages
        ..clear()
        ..addAll(page);
      hasEarlier = page.length >= _page && page.first.seq > 1;
      loaded = true;
      problem = null;
    } on RoomRefusal catch (refusal) {
      problem = refusal;
      if (refusal.code == 'no_room') gone = true;
    }
    _changed();
    await markSeen();
  }

  Future<void> loadEarlier() async {
    if (messages.isEmpty) return;
    try {
      final answer = await rooms.link.call('room.read', {
        'room': id,
        'before': messages.first.seq,
        'limit': _page,
      });
      final page = _read(answer);
      hasEarlier = page.length >= _page && page.first.seq > 1;
      _take(page);
    } on RoomRefusal catch (refusal) {
      problem = refusal;
      _changed();
    }
  }

  /// After a break: what came since its newest, with nothing twice.
  Future<void> catchUp() async {
    if (!loaded) return load();
    try {
      var after = messages.isEmpty ? 0 : messages.last.seq;
      while (true) {
        final answer = await rooms.link.call('room.read', {
          'room': id,
          'after': after,
          'limit': 200,
        });
        final page = _read(answer);
        _take(page);
        if (page.length < 200) break;
        after = page.last.seq;
      }
      await markSeen();
    } on RoomRefusal catch (refusal) {
      problem = refusal;
      if (refusal.code == 'no_room') gone = true;
      _changed();
    }
  }

  List<RoomMessage> _read(RoomJson answer) {
    rooms._takePeople(answer['people']);
    if (answer['members'] is List) {
      members = [
        for (final m in _objects(answer['members'])) RoomMember.fromJson(m),
      ];
    }
    if (answer['manage'] is bool) manage = answer['manage'] as bool;
    return [
      for (final m in _objects(answer['messages'])) RoomMessage.fromJson(m),
    ]..sort((a, b) => a.seq.compareTo(b.seq));
  }

  void _take(List<RoomMessage> arrived) {
    final known = {for (final m in messages) m.seq};
    var added = false;
    for (final message in arrived) {
      if (known.add(message.seq)) {
        messages.add(message);
        added = true;
      }
      if (message.from == rooms.you) {
        outgoing.removeWhere((each) => each.id == message.id);
      }
    }
    if (added) messages.sort((a, b) => a.seq.compareTo(b.seq));
    _changed();
    if (added && watching) unawaited(markSeen());
  }

  void _members(List<RoomMember> list) {
    members = list;
    final me = list.where((member) => member.who == rooms.you).firstOrNull;
    if (me != null) manage = me.admin;
    _changed();
  }

  /// Shows [refusal] as why the last change didn't go.
  void showProblem(RoomRefusal refusal) {
    problem = refusal;
    _changed();
  }

  void _gone() {
    gone = true;
    problem = const RoomRefusal('no_room');
    _changed();
  }

  int _seenSent = 0;

  /// Tells the host the person has seen up to the newest message.
  Future<void> markSeen() async {
    if (!watching || messages.isEmpty) return;
    final seq = messages.last.seq;
    if (seq <= _seenSent || seq <= (summary?.seen ?? 0)) return;
    _seenSent = seq;
    if (summary case final known?) {
      rooms.rooms = [
        for (final room in rooms.rooms)
          room.id == id ? known.copyWith(seen: seq) : room,
      ];
      rooms.notifyListeners();
    }
    try {
      await rooms.link.call('room.seen', {'room': id, 'seq': seq});
    } on RoomRefusal {
      _seenSent = 0;
    }
  }

  /// Sends [text]; it shows as waiting until the host has it.
  Future<void> post(String text) =>
      _send(RoomOutgoing(id: _postId(), text: text)..problem = null);

  /// Sends a refused or lost message again, under its own id.
  Future<void> retry(RoomOutgoing message) {
    message.problem = null;
    return _send(message, again: true);
  }

  void discard(RoomOutgoing message) {
    outgoing.remove(message);
    _changed();
  }

  Future<void> _send(RoomOutgoing message, {bool again = false}) async {
    if (!again) outgoing.add(message);
    _changed();
    try {
      final answer = await rooms.link.call('room.post', {
        'room': id,
        'text': message.text,
        'id': message.id,
      });
      // The follow brings it as the others see it; until then, it shows
      // as the host answered.
      _take([
        RoomMessage(
          seq: _int(answer['seq']),
          id: message.id,
          from: rooms.you,
          at: _int(answer['at']),
          text: message.text,
        ),
      ]);
    } on RoomRefusal catch (refusal) {
      message.problem = refusal;
      if (refusal.code == 'no_room') gone = true;
      _changed();
    }
  }

  Future<void> add(List<String> people) async {
    await rooms.link.call('room.members', {
      'room': id,
      'add': [
        for (final who in people) {'who': who, 'bundle': 'room_member'},
      ],
      'remove': const <String>[],
    });
    await _reread();
  }

  /// Makes [who] an admin, or a member again.
  Future<void> setAdmin(String who, {required bool admin}) async {
    await rooms.link.call('room.members', {
      'room': id,
      'add': [
        {'who': who, 'bundle': admin ? 'room_admin' : 'room_member'},
      ],
      'remove': const <String>[],
    });
    await _reread();
  }

  Future<void> remove(String who) async {
    await rooms.link.call('room.members', {
      'room': id,
      'add': const <Object>[],
      'remove': [who],
    });
    await _reread();
  }

  /// Members as the host has them now, after a change of the person's.
  Future<void> _reread() async {
    final answer = await rooms.link.call('room.read', {
      'room': id,
      'after': messages.isEmpty ? 0 : messages.last.seq,
      'limit': 200,
    });
    _take(_read(answer));
  }

  /// A view lets go of it; the last one forgets it.
  void release() {
    if (--_holders > 0) return;
    rooms._threads.remove(id);
    dispose();
  }

  void _changed() {
    if (_holders > 0) notifyListeners();
  }
}

final _random = Random.secure();

String _postId() {
  const letters =
      'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789';
  return List.generate(
    22,
    (_) => letters[_random.nextInt(letters.length)],
  ).join();
}

String _string(Object? value) => value is String ? value : '';

int _int(Object? value) => value is int ? value : 0;

List<String> _strings(Object? value) =>
    value is List ? value.whereType<String>().toList() : const [];

List<RoomJson> _objects(Object? value) =>
    value is List ? value.whereType<RoomJson>().toList() : const [];
