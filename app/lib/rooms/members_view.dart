// A group's Members, New group and Add people: on a phone sheets nearly
// the screen's height, elsewhere dialogs. Members lists everyone, admins
// first, "Admin" at their end; an admin also adds people, makes others
// admins or members again, and removes them. Leave group… is everyone's.
// People are found among the organization's by the host (room.people).
import 'dart:async';

import 'package:flutter/widgets.dart';

import '../controls.dart';
import '../forms.dart' show FormFrame;
import '../identity.dart';
import '../mobile/haptics.dart';
import '../mobile/metrics.dart' show TypeScale, glyphWithText;
import '../mobile/presentation.dart' show SheetAction, showActions, showEditor;
import '../visible_codes.dart' show nameInText;
import 'room_client.dart';
import 'room_view.dart' show RoomPersonAvatar, peopleCount;
import 'rooms.dart';

/// A dialog's body on a wide screen: a list's room, whatever it holds.
Widget _sized(BuildContext context, Widget child) => isPhoneLayout(context)
    ? child
    : SizedBox(width: 460, height: 500, child: child);

/// Members of [thread]'s group, [title]; whether the person left it from
/// there.
Future<bool> showMembers(
  BuildContext context,
  Rooms rooms,
  RoomThread thread,
  String title,
) async {
  var left = false;
  await showEditor(
    context,
    title: nameInText(title),
    builder: (context, close) => _sized(
      context,
      _Members(
        rooms: rooms,
        thread: thread,
        title: title,
        done: close,
        onLeft: () {
          left = true;
          close();
        },
      ),
    ),
  );
  return left;
}

/// New group: a name and people, then Create; completes with the new
/// group's id, or null.
Future<String?> showNewGroup(BuildContext context, Rooms rooms) async {
  String? made;
  await showEditor(
    context,
    title: 'New group',
    builder: (context, close) => _sized(
      context,
      _NewGroup(
        rooms: rooms,
        cancel: close,
        done: (id) {
          made = id;
          close();
        },
      ),
    ),
  );
  return made;
}

/// Leave group…, by the first case that applies: the last admin with
/// others in it is told to choose another admin first ([chooseAdmin]),
/// with no question, or, when none of the others may be one, what to do
/// instead; alone in it, the confirm says the organization's
/// admins can still read it; otherwise the plain confirm. Whether the
/// person left.
Future<bool> leaveGroup(
  BuildContext context,
  Rooms rooms,
  RoomThread thread,
  String title, {
  VoidCallback? chooseAdmin,
}) async {
  final group = nameInText(title);
  Future<bool> onlyAdmin() async {
    var choose = false;
    await showModal(
      context,
      (context, close) => FormFrame(
        title: "You're the only admin of $group",
        body: 'Make someone else an admin first, so $group still has one.',
        fields: const [],
        error: null,
        submitLabel: 'Choose an admin…',
        onSubmit: () {
          choose = true;
          close();
        },
        onCancel: close,
      ),
    );
    if (choose) chooseAdmin?.call();
    return false;
  }

  Future<bool> noneMayRun() async {
    final at = rooms.org == null ? '' : ' at ${rooms.org}';
    await showModal(
      context,
      (context, close) => FormFrame(
        title: "You're the only admin of $group",
        body:
            'Only people$at who can make groups can be admins of one. '
            'Remove the others first, or ask someone who can make groups '
            'to join.',
        fields: const [],
        error: null,
        submitLabel: 'OK',
        cancelLabel: null,
        onSubmit: close,
        onCancel: close,
      ),
    );
    return false;
  }

  Future<bool> soleAdmin() =>
      thread.members.any((m) => m.who != rooms.you && m.mayAdmin)
      ? onlyAdmin()
      : noneMayRun();

  final me = thread.members.where((m) => m.who == rooms.you).firstOrNull;
  final others = thread.members.where((m) => m.who != rooms.you).toList();
  if (me != null &&
      me.admin &&
      others.isNotEmpty &&
      !others.any((m) => m.admin)) {
    return soleAdmin();
  }
  final sure = await showActions<bool>(
    context,
    title: 'Leave $group?',
    message: others.isEmpty
        ? "You're the last one in $group. "
              '${rooms.org == null ? "Your organization's" : "${rooms.org}'s"} '
              'admins can still read it.'
        : "You won't see its messages anymore. An admin can add you back.",
    actions: const [SheetAction('Leave', true, destructive: true)],
  );
  if (sure != true || !context.mounted) return false;
  try {
    await rooms.leave(thread.id);
    return true;
  } on RoomRefusal catch (refusal) {
    if (!context.mounted) return false;
    if (refusal.code == 'last_admin') return soleAdmin();
    thread.showProblem(refusal);
    return false;
  }
}

class _Members extends StatelessWidget {
  const _Members({
    required this.rooms,
    required this.thread,
    required this.title,
    required this.done,
    required this.onLeft,
  });

  final Rooms rooms;
  final RoomThread thread;
  final String title;
  final VoidCallback done;
  final VoidCallback onLeft;

  Future<void> _add(BuildContext context) => showEditor(
    context,
    title: 'Add people',
    builder: (context, close) =>
        _sized(context, _AddPeople(rooms: rooms, thread: thread, done: close)),
  );

  Future<void> _actions(BuildContext context, RoomMember member) async {
    final name = nameInText(rooms.person(member.who).shown);
    final chosen = await showActions<String>(
      context,
      title: name,
      actions: [
        if (member.admin)
          const SheetAction('Remove as admin', 'member')
        else if (member.mayAdmin)
          const SheetAction('Make admin', 'admin'),
        const SheetAction('Remove from group…', 'remove', destructive: true),
      ],
    );
    if (!context.mounted || chosen == null) return;
    if (chosen == 'remove') {
      final sure = await showActions<bool>(
        context,
        title: 'Remove $name from ${nameInText(title)}?',
        message: "$name won't see its messages anymore.",
        actions: const [SheetAction('Remove', true, destructive: true)],
      );
      if (sure != true) return;
    }
    try {
      switch (chosen) {
        case 'remove':
          await thread.remove(member.who);
        case 'admin':
          await thread.setAdmin(member.who, admin: true);
        case 'member':
          await thread.setAdmin(member.who, admin: false);
      }
    } on RoomRefusal catch (refusal) {
      thread.showProblem(
        chosen == 'admin' && refusal.code == 'not_granted' && thread.manage
            ? const RoomRefusal(RoomRefusal.cantRun)
            : refusal,
      );
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([thread, rooms]),
    builder: (context, _) {
      final palette = Palette.of(context);
      final type = TypeScale.of(context);
      final members = [...thread.members]
        ..sort((a, b) {
          if (a.admin != b.admin) return a.admin ? -1 : 1;
          return rooms
              .person(a.who)
              .shown
              .toLowerCase()
              .compareTo(rooms.person(b.who).shown.toLowerCase());
        });
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(
                child: Text(
                  peopleCount(members.length),
                  style: type.caption.copyWith(color: palette.textMuted),
                ),
              ),
              if (thread.manage && !thread.gone)
                Button(label: 'Add people…', onPressed: () => _add(context)),
            ],
          ),
          const SizedBox(height: Space.s),
          Expanded(
            child: ListView(
              children: [
                for (final member in members)
                  _PersonRow(
                    key: ValueKey('room-member:${member.who}'),
                    person: rooms.person(member.who),
                    you: member.who == rooms.you,
                    admin: member.admin,
                    moreHint: member.admin
                        ? 'Remove as admin, or remove from group'
                        : member.mayAdmin
                        ? 'Make admin, or remove from group'
                        : 'Remove from group',
                    onMore:
                        thread.manage && member.who != rooms.you && !thread.gone
                        ? () => unawaited(_actions(context, member))
                        : null,
                  ),
              ],
            ),
          ),
          if (thread.problem case final problem?
              when thread.loaded && problem.code != RoomRefusal.unreachable)
            Padding(
              padding: const EdgeInsets.only(top: Space.s),
              child: Text(
                roomProblemText(problem),
                style: type.caption.copyWith(color: palette.danger),
              ),
            ),
          const SizedBox(height: Space.m),
          Row(
            children: [
              if (!thread.gone)
                Button(
                  label: 'Leave group…',
                  danger: true,
                  onPressed: () async {
                    final left = await leaveGroup(
                      context,
                      rooms,
                      thread,
                      title,
                    );
                    if (left) onLeft();
                  },
                ),
              const Spacer(),
              if (!isPhoneLayout(context))
                Button(label: 'Done', primary: true, onPressed: done),
            ],
          ),
        ],
      );
    },
  );
}

/// Someone in a list: their picture, "Ana (you)" over their email,
/// "Admin" at the end, and what can be done to them, or a box to tick
/// when picking.
class _PersonRow extends StatelessWidget {
  const _PersonRow({
    super.key,
    required this.person,
    this.you = false,
    this.admin = false,
    this.onMore,
    this.moreHint = 'Make admin, or remove from group',
    this.picked,
    this.onTap,
  });

  final RoomPerson person;
  final bool you;
  final bool admin;
  final VoidCallback? onMore;

  /// What [onMore] offers, for screen readers.
  final String moreHint;

  /// Picking: whether it's ticked; null when not picking. With no
  /// [onTap], ticked for good (the person themselves, those already in).
  final bool? picked;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final touch = isPhoneLayout(context);
    final name = you
        ? '${nameInText(person.shown)} (you)'
        : nameInText(person.shown);
    final tap = onTap ?? onMore;
    final fixed = picked != null && onTap == null;
    return Semantics(
      button: tap != null,
      checked: picked,
      enabled: !fixed,
      label: [
        name,
        if (person.name.isNotEmpty && person.email.isNotEmpty) person.email,
        if (admin) 'Admin',
      ].join(', '),
      hint: onMore != null ? moreHint : null,
      excludeSemantics: true,
      child: Pressable(
        onTap: tap,
        builder: (context, hovered) => Container(
          constraints: const BoxConstraints(minHeight: 44),
          padding: const EdgeInsets.symmetric(
            vertical: Space.xs,
            horizontal: Space.xs,
          ),
          decoration: BoxDecoration(
            color: hovered && tap != null ? palette.hover : null,
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          child: Row(
            children: [
              if (picked case final picked?) ...[
                _Tick(on: picked, fixed: fixed),
                const SizedBox(width: Space.m),
              ],
              RoomPersonAvatar(person: person),
              const SizedBox(width: Space.m),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(name, style: type.body.copyWith(color: palette.text)),
                    if (person.name.isNotEmpty && person.email.isNotEmpty)
                      Text(
                        person.email,
                        style: type.caption.copyWith(color: palette.textFaint),
                      ),
                  ],
                ),
              ),
              if (admin) ...[
                const SizedBox(width: Space.s),
                Text(
                  'Admin',
                  style: type.caption.copyWith(color: palette.textMuted),
                ),
              ],
              if (onMore != null)
                SizedBox(
                  width: touch ? 44 : 28,
                  child: Center(
                    child: glyphWithText(
                      context,
                      ExtensionGlyph(
                        icon: 'ellipsis',
                        name: '',
                        color: palette.textMuted,
                        size: touch ? 20 : 16,
                      ),
                      size: touch ? 20 : 16,
                    ),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Finding people among the organization's and ticking some: a search
/// field over what the host finds. [fixed] stay ticked and can't be
/// unticked (the person, those already in the group), first.
class _Picker extends StatefulWidget {
  const _Picker({
    required this.rooms,
    required this.picked,
    required this.onChanged,
    this.fixed = const [],
    this.admins = const {},
  });

  final Rooms rooms;
  final Set<String> picked;
  final VoidCallback onChanged;
  final List<String> fixed;
  final Set<String> admins;

  @override
  State<_Picker> createState() => _PickerState();
}

class _PickerState extends State<_Picker> {
  final _query = TextEditingController();
  List<RoomPerson> _found = const [];
  RoomRefusal? _problem;
  var _looking = true;
  Timer? _wait;
  var _asked = 0;

  @override
  void initState() {
    super.initState();
    _query.addListener(() {
      _wait?.cancel();
      _wait = Timer(const Duration(milliseconds: 250), _find);
    });
    _find();
  }

  @override
  void dispose() {
    _wait?.cancel();
    _query.dispose();
    super.dispose();
  }

  Future<void> _find() async {
    final asked = ++_asked;
    setState(() => _looking = true);
    try {
      final found = await widget.rooms.findPeople(_query.text);
      if (!mounted || asked != _asked) return;
      setState(() {
        _found = found;
        _problem = null;
        _looking = false;
      });
    } on RoomRefusal catch (refusal) {
      if (!mounted || asked != _asked) return;
      setState(() {
        _problem = refusal;
        _looking = false;
      });
    }
  }

  void _toggle(String who) {
    unawaited(Haptics.selection());
    if (!widget.picked.remove(who)) widget.picked.add(who);
    widget.onChanged();
    setState(() {});
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final org = widget.rooms.org;
    final fixed = widget.fixed.toSet();
    final searching = _query.text.trim().isNotEmpty;
    // Ticked ones stay listed while the search moves on.
    final ticked = [
      for (final who in widget.picked)
        if (!_found.any((person) => person.who == who))
          widget.rooms.person(who),
    ];
    final rows = [
      for (final who in widget.fixed)
        if (!searching) widget.rooms.person(who),
      ...ticked,
      for (final person in _found)
        if (!fixed.contains(person.who)) person,
    ];
    final others = rows.where((p) => !fixed.contains(p.who)).length;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        TextField(
          controller: _query,
          placeholder: org == null ? 'Search people' : 'Search people in $org',
          semanticsLabel: 'Search people',
          autocorrect: false,
        ),
        const SizedBox(height: Space.s),
        Expanded(
          child: ListView(
            children: [
              for (final person in rows)
                _PersonRow(
                  key: ValueKey('room-pick:${person.who}'),
                  person: person,
                  you: person.who == widget.rooms.you,
                  admin: widget.admins.contains(person.who),
                  picked:
                      fixed.contains(person.who) ||
                      widget.picked.contains(person.who),
                  onTap: fixed.contains(person.who)
                      ? null
                      : () => _toggle(person.who),
                ),
              if (others == 0)
                Padding(
                  padding: const EdgeInsets.all(Space.l),
                  child: Text(
                    _problem != null
                        ? roomProblemText(_problem!)
                        : _looking
                        ? 'Searching…'
                        : searching
                        ? 'No one matches “${_query.text.trim()}”.'
                        : 'No one else to add yet.',
                    textAlign: TextAlign.center,
                    style: type.body.copyWith(color: palette.textMuted),
                  ),
                ),
            ],
          ),
        ),
      ],
    );
  }
}

/// "2 people chosen", "1 person chosen".
String chosenText(int count) =>
    count == 1 ? '1 person chosen' : '$count people chosen';

class _NewGroup extends StatefulWidget {
  const _NewGroup({
    required this.rooms,
    required this.done,
    required this.cancel,
  });

  final Rooms rooms;
  final void Function(String id) done;
  final VoidCallback cancel;

  @override
  State<_NewGroup> createState() => _NewGroupState();
}

class _NewGroupState extends State<_NewGroup> {
  final _name = TextEditingController();
  final _picked = <String>{};
  RoomRefusal? _problem;
  var _making = false;

  @override
  void initState() {
    super.initState();
    _name.addListener(() => setState(() {}));
  }

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  String get _named => _name.text.trim();

  bool get _ready =>
      !_making &&
      _named.isNotEmpty &&
      _named.characters.length <= roomNameLimit &&
      _picked.isNotEmpty;

  Future<void> _create() async {
    if (!_ready) return;
    setState(() => _making = true);
    try {
      final id = await widget.rooms.create(_named, [..._picked]);
      unawaited(Haptics.success());
      widget.done(id);
    } on RoomRefusal catch (refusal) {
      if (mounted) {
        setState(() {
          _problem = refusal;
          _making = false;
        });
      }
    }
  }

  String _problemText(RoomRefusal refusal) {
    final org = widget.rooms.org;
    return switch (refusal.code) {
      'not_granted' =>
        org == null
            ? "You can't make groups here."
            : "You can't make groups in $org.",
      RoomRefusal.unreachable =>
        org == null
            ? "Can't reach your groups. Try again in a moment."
            : "Can't reach $org's messages. Try again in a moment.",
      _ => roomProblemText(refusal),
    };
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final tooLong = _named.characters.length > roomNameLimit;
    final phone = isPhoneLayout(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text('Name', style: type.caption.copyWith(color: palette.textMuted)),
        const SizedBox(height: Space.xs),
        TextField(
          controller: _name,
          placeholder: 'Sales',
          semanticsLabel: 'Name',
          autofocus: true,
          onSubmitted: (_) => unawaited(_create()),
        ),
        if (tooLong)
          Padding(
            padding: const EdgeInsets.only(top: Space.xs),
            child: Text(
              'Names can be up to $roomNameLimit characters.',
              style: type.caption.copyWith(color: palette.danger),
            ),
          ),
        const SizedBox(height: Space.m),
        Text(
          chosenText(_picked.length),
          style: type.caption.copyWith(color: palette.textMuted),
        ),
        const SizedBox(height: Space.xs),
        Expanded(
          child: _Picker(
            rooms: widget.rooms,
            picked: _picked,
            fixed: [if (widget.rooms.you.isNotEmpty) widget.rooms.you],
            admins: {widget.rooms.you},
            onChanged: () => setState(() {}),
          ),
        ),
        if (_problem case final problem?)
          Padding(
            padding: const EdgeInsets.only(top: Space.s),
            child: Text(
              _problemText(problem),
              style: type.caption.copyWith(color: palette.danger),
            ),
          ),
        const SizedBox(height: Space.m),
        Row(
          children: [
            const Spacer(),
            if (!phone) ...[
              Button(label: 'Cancel', onPressed: widget.cancel),
              const SizedBox(width: Space.s),
            ],
            Button(
              label: _making ? 'Creating…' : 'Create',
              primary: true,
              onPressed: _ready ? _create : null,
            ),
          ],
        ),
      ],
    );
  }
}

class _AddPeople extends StatefulWidget {
  const _AddPeople({
    required this.rooms,
    required this.thread,
    required this.done,
  });

  final Rooms rooms;
  final RoomThread thread;
  final VoidCallback done;

  @override
  State<_AddPeople> createState() => _AddPeopleState();
}

class _AddPeopleState extends State<_AddPeople> {
  final _picked = <String>{};
  RoomRefusal? _problem;
  var _adding = false;

  Future<void> _add() async {
    if (_picked.isEmpty || _adding) return;
    setState(() => _adding = true);
    try {
      await widget.thread.add([..._picked]);
      unawaited(Haptics.success());
      widget.done();
    } on RoomRefusal catch (refusal) {
      if (mounted) {
        setState(() {
          _problem = refusal;
          _adding = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final members = widget.thread.members;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Expanded(
          child: _Picker(
            rooms: widget.rooms,
            picked: _picked,
            fixed: [for (final m in members) m.who],
            admins: {
              for (final m in members)
                if (m.admin) m.who,
            },
            onChanged: () => setState(() {}),
          ),
        ),
        if (_problem case final problem?)
          Padding(
            padding: const EdgeInsets.only(top: Space.s),
            child: Text(
              roomProblemText(problem),
              style: type.caption.copyWith(color: palette.danger),
            ),
          ),
        const SizedBox(height: Space.m),
        Align(
          alignment: Alignment.centerRight,
          child: Button(
            label: 'Add',
            primary: true,
            onPressed: _picked.isEmpty || _adding ? null : _add,
          ),
        ),
      ],
    );
  }
}

/// A box to tick: a rounded square, filled with the signal color and a
/// white check when ticked; faded when it can't change. It grows with the
/// text.
class _Tick extends StatelessWidget {
  const _Tick({required this.on, required this.fixed});

  final bool on;
  final bool fixed;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final size = MediaQuery.textScalerOf(context).scale(18).clamp(18.0, 36.0);
    final fill = fixed ? palette.textFaint : palette.signal;
    return AnimatedContainer(
      duration: Motion.fast,
      width: size,
      height: size,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: on ? fill : const Color(0x00000000),
        borderRadius: BorderRadius.circular(size / 4.5),
        border: Border.all(color: on ? fill : palette.textFaint, width: 1.5),
      ),
      child: on
          ? ExtensionGlyph(
              icon: 'check',
              name: '',
              color: const Color(0xFFFFFFFF),
              size: size * 0.7,
            )
          : null,
    );
  }
}
