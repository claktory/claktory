// Groups: the person's rooms on the Claktory that hosts them, wherever
// the Workspace names one (an organization's chat Claktory). On a Mac and
// an iPad a section of the sidebar under Chats, a group opening in the
// main pane where a conversation shows; on a phone the same section in the
// menu, a group a page of its own. Groups, the page, lists them all at
// full width.
import 'dart:async';

import 'package:flutter/widgets.dart';

import '../backend.dart' show Backend;
import '../controls.dart';
import '../identity.dart';
import '../mobile/header.dart';
import '../mobile/metrics.dart' show TypeScale;
import '../mobile/navigation.dart';
import '../scope.dart';
import '../visible_codes.dart' show nameInText;
import 'members_view.dart' show showNewGroup;
import 'room_client.dart';
import 'room_view.dart';
import 'rooms.dart';

/// Where [backend]'s rooms are reached, or null where it has no rooms
/// host. The same link while nothing about it changes: a new one starts
/// the rooms again. Set by the carried link once the Workspace names a
/// host, and by tests.
RoomLink? Function(Backend backend) roomLinkFor = (_) => null;

/// Whether the person here was given only the message app: then Groups is
/// the whole app. Set where the Workspace says what the person holds (an
/// organization's Claktory), and by tests.
bool Function(Backend backend) messageAppOnlyFor = (_) => false;

/// The organization's name, for the words that name it; null where it
/// isn't known.
String? Function(Backend backend) orgNameFor = (_) => null;

final _roomsOf = Expando<Rooms>('rooms');

/// [backend]'s rooms, read and followed from the first time they're
/// asked for; null where it has none.
Rooms? roomsOf(Backend backend) {
  final link = roomLinkFor(backend);
  final known = _roomsOf[backend];
  if (link == null) {
    if (known != null) {
      _roomsOf[backend] = null;
      known.dispose();
    }
    return null;
  }
  if (known != null && identical(known.link, link)) {
    return known..org = orgNameFor(backend);
  }
  known?.dispose();
  final rooms = Rooms(link)..org = orgNameFor(backend);
  _roomsOf[backend] = rooms;
  unawaited(rooms.start());
  return rooms;
}

final _openRoom = Expando<ValueNotifier<String?>>('open room');

/// The group shown in the main pane on a Mac or an iPad while Groups is
/// the page shown; null for every group.
ValueNotifier<String?> openRoomOf(Rooms rooms) =>
    _openRoom[rooms] ??= ValueNotifier<String?>(null);

/// Opens group [id]: a page on a phone, else the main pane. [typing]
/// puts the cursor in its box (a group just made).
void openRoom(
  BuildContext context,
  Rooms rooms,
  String id, {
  bool typing = false,
}) {
  final routes = PhoneRoutes.of(context);
  if (routes != null) {
    routes.closeDrawer();
    unawaited(
      routes.push<void>(
        PhoneRoute(
          id: 'room:$id',
          builder: (_) => RoomView(
            key: ValueKey('room:$id'),
            rooms: rooms,
            roomId: id,
            typing: typing,
            close: routes.pop,
          ),
        ),
      ),
    );
    return;
  }
  openRoomOf(rooms).value = id;
  _typingIn = typing ? id : null;
  final scope = AppScope.scope(context);
  scope.history.clear();
  scope.page.value = AppPage.messages;
}

/// The group opened in the main pane with the cursor to go in its box.
String? _typingIn;

/// Groups, every group: on a phone a page, else the main pane.
void openGroups(BuildContext context, Rooms rooms) {
  unawaited(rooms.refresh());
  final routes = PhoneRoutes.of(context);
  if (routes != null) {
    routes.closeDrawer();
    unawaited(
      routes.push<void>(
        PhoneRoute(
          id: 'groups',
          builder: (_) => MessagesPage(rooms: rooms),
        ),
      ),
    );
    return;
  }
  openRoomOf(rooms).value = null;
  final scope = AppScope.scope(context);
  scope.history.clear();
  scope.page.value = AppPage.messages;
}

/// New group, then the group it made, the cursor in its box.
Future<void> newGroup(BuildContext context, Rooms rooms) async {
  final id = await showNewGroup(context, rooms);
  if (id != null && id.isNotEmpty && context.mounted) {
    openRoom(context, rooms, id, typing: true);
  }
}

/// What a group's row says to VoiceOver: "Sales, 3 new messages".
String groupRowLabel(String title, int unread) => switch (unread) {
  0 => title,
  1 => '$title, 1 new message',
  _ => '$title, $unread new messages',
};

/// What the list says with no groups.
String noGroupsText(Rooms rooms) => rooms.mayCreate
    ? 'No groups yet.'
    : 'No groups yet. When someone adds you to one, it shows here.';

/// Why the list can't show now.
String groupsProblemText(Rooms rooms, RoomRefusal refusal) =>
    refusal.code == RoomRefusal.unreachable
    ? unreachableText(rooms)
    : roomProblemText(refusal);

/// Groups as a page: on a Mac or an iPad the group chosen in the
/// sidebar, or every group when none is; on a phone every group, under
/// Back and New group.
class MessagesPage extends StatelessWidget {
  const MessagesPage({super.key, this.rooms, this.onMenu});

  /// The rooms shown; [roomsOf] the shown Claktory's when null.
  final Rooms? rooms;

  /// On a phone where Groups is the whole app: Menu in Back's place.
  final VoidCallback? onMenu;

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    final rooms = this.rooms ?? roomsOf(backend);
    final routes = PhoneRoutes.of(context);
    void back() {
      if (this.rooms != null && routes != null) {
        routes.pop();
      } else {
        AppScope.closePage(context);
      }
    }

    if (rooms == null) {
      final palette = Palette.of(context);
      return Center(
        child: Text(
          "Groups aren't available here.",
          style: TypeScale.of(context).body.copyWith(color: palette.textMuted),
        ),
      );
    }
    return ListenableBuilder(
      listenable: openRoomOf(rooms),
      builder: (context, _) {
        final open = routes == null ? openRoomOf(rooms).value : null;
        if (open != null) {
          final typing = _typingIn == open;
          _typingIn = null;
          return RoomView(
            key: ValueKey('room:$open'),
            rooms: rooms,
            roomId: open,
            typing: typing,
            onLeft: () => openRoomOf(rooms).value = null,
          );
        }
        // Given only the message app on a wide screen, the sidebar lists
        // them already: the pane waits for one.
        if (routes == null && messageAppOnlyFor(backend)) {
          return ListenableBuilder(
            listenable: rooms,
            builder: (context, _) => rooms.rooms.isEmpty
                ? _AllGroups(rooms: rooms)
                : Center(
                    child: Text(
                      'Choose a group.',
                      style: TypeScale.of(context).body
                          .copyWith(color: Palette.of(context).textMuted),
                    ),
                  ),
          );
        }
        return ListenableBuilder(
          listenable: rooms,
          builder: (context, _) => _AllGroups(
            rooms: rooms,
            onBack: routes != null && onMenu == null ? back : null,
            onMenu: onMenu,
          ),
        );
      },
    );
  }
}

class _AllGroups extends StatelessWidget {
  const _AllGroups({required this.rooms, this.onBack, this.onMenu});

  final Rooms rooms;

  /// Back on a phone.
  final VoidCallback? onBack;

  /// Menu on a phone where Groups is the whole app.
  final VoidCallback? onMenu;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final phone = onBack != null || onMenu != null;
    final empty = rooms.loaded && rooms.rooms.isEmpty;
    final problem = rooms.problem;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (phone)
          PhoneHeader(
            leading: onMenu != null
                ? HeaderButton.menu(onTap: onMenu!)
                : HeaderButton.back(onTap: onBack!),
            title: Text(
              'Groups',
              style: type.emphasis.copyWith(color: palette.text),
            ),
            trailing: [
              if (rooms.mayCreate)
                HeaderButton(
                  label: 'New group',
                  onTap: () => unawaited(newGroup(context, rooms)),
                  glyph: (color) => ExtensionGlyph(
                    icon: 'plus',
                    name: '+',
                    color: color,
                    size: 20,
                  ),
                ),
            ],
          )
        else ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(
              Space.l,
              Space.m,
              Space.l,
              Space.m,
            ),
            child: Row(
              children: [
                Expanded(
                  child: Text(
                    'Groups',
                    style: type.emphasis.copyWith(color: palette.text),
                  ),
                ),
                if (rooms.mayCreate)
                  Button(
                    label: 'New group',
                    onPressed: () => unawaited(newGroup(context, rooms)),
                  ),
              ],
            ),
          ),
          Container(height: 1, color: palette.hairline),
        ],
        if (problem != null && rooms.loaded)
          Padding(
            padding: const EdgeInsets.fromLTRB(Space.l, Space.s, Space.l, 0),
            child: Text(
              groupsProblemText(rooms, problem),
              style: type.caption.copyWith(color: palette.textMuted),
            ),
          ),
        Expanded(
          child: empty || !rooms.loaded
              ? Center(
                  child: Padding(
                    padding: const EdgeInsets.all(Space.xl),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(
                          problem != null && !rooms.loaded
                              ? groupsProblemText(rooms, problem)
                              : rooms.loaded
                              ? noGroupsText(rooms)
                              : 'Loading groups…',
                          textAlign: TextAlign.center,
                          style: type.body.copyWith(color: palette.textMuted),
                        ),
                        if (empty && rooms.mayCreate) ...[
                          const SizedBox(height: Space.m),
                          Button(
                            label: 'New group',
                            primary: true,
                            onPressed: () =>
                                unawaited(newGroup(context, rooms)),
                          ),
                        ],
                      ],
                    ),
                  ),
                )
              : ListView(
                  children: [
                    for (final room in rooms.rooms)
                      _GroupRow(
                        key: ValueKey('room-full:${room.id}'),
                        rooms: rooms,
                        room: room,
                        onTap: () => openRoom(context, rooms, room.id),
                      ),
                  ],
                ),
        ),
      ],
    );
  }
}

/// A group on the full list: the people glyph, its name (bold while
/// something's new, with how many) over how many are in it.
class _GroupRow extends StatelessWidget {
  const _GroupRow({
    super.key,
    required this.rooms,
    required this.room,
    required this.onTap,
  });

  final Rooms rooms;
  final RoomSummary room;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final title = rooms.title(room);
    final unread = room.unread;
    return Semantics(
      button: true,
      label: groupRowLabel(title, unread),
      excludeSemantics: true,
      onTap: onTap,
      child: Pressable(
        onTap: onTap,
        builder: (context, hovered) => Container(
          constraints: const BoxConstraints(minHeight: 56),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.l,
            vertical: Space.s,
          ),
          color: hovered ? palette.hover : null,
          child: Row(
            children: [
              SizedBox.square(
                dimension: 32,
                child: Center(
                  child: ExtensionGlyph(
                    icon: 'users',
                    name: '',
                    color: palette.textFaint,
                    size: 20,
                  ),
                ),
              ),
              const SizedBox(width: Space.m),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      nameInText(title),
                      style: type.body.copyWith(
                        color: palette.text,
                        fontWeight: unread > 0 ? FontWeight.w600 : null,
                      ),
                    ),
                    Text(
                      peopleCount(room.members),
                      style: type.caption.copyWith(color: palette.textFaint),
                    ),
                  ],
                ),
              ),
              if (unread > 0) ...[
                const SizedBox(width: Space.s),
                Text(
                  unread > 99 ? '99+' : '$unread',
                  style: type.caption.copyWith(color: palette.textMuted),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}
