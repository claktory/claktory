// A group: its name and how many are in it over the history, oldest at
// the top and the newest above the box. Others' messages on the left
// under their picture and name once per run, the person's own on the
// right, changes in who's in it as quiet lines, and "New" above the first
// message the person hadn't seen. Plain text, never Markdown: these are
// people's words. On a phone it's a page of its own with Back; elsewhere
// it fills the main pane, where a conversation shows.
import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../avatar.dart';
import '../controls.dart';
import '../identity.dart';
import '../message_time.dart' show dayLine;
import '../mobile/composer.dart' show PhoneComposerRow;
import '../mobile/haptics.dart';
import '../mobile/header.dart';
import '../mobile/metrics.dart' show TypeScale, glyphGrowth, glyphWithText;
import '../people/my_identity.dart' show peopleAvatarOf;
import '../transcript.dart' show Bubble;
import '../visible_codes.dart' show nameInText, proseCodes;
import 'members_view.dart';
import 'room_client.dart';
import 'rooms.dart';

/// "5 people", "1 person".
String peopleCount(int count) => count == 1 ? '1 person' : '$count people';

/// "Ana", "Ana and Bob", "Ana, Bob and Carol".
String namesInText(List<String> names) => switch (names.length) {
  0 => '',
  1 => names.single,
  _ => '${names.sublist(0, names.length - 1).join(', ')} and ${names.last}',
};

/// A change in who's in [title] as its quiet line says it: "Ana added
/// Carol", "Ana added you", "You made Sales with Ana and Bob.".
String eventLine(Rooms rooms, RoomMessage message, String title) {
  String name(String who) =>
      who == rooms.you ? 'you' : nameInText(rooms.person(who).shown);
  final mine = message.from == rooms.you;
  final by = mine ? 'You' : name(message.from);
  final whom = namesInText([for (final who in message.who) name(who)]);
  final group = nameInText(title);
  return switch (message.event) {
    RoomEvent.created =>
      mine
          ? 'You made $group with ${namesInText([for (final who in message.who)
              if (who != rooms.you) name(who)])}.'
          : '$by made $group',
    RoomEvent.added => '$by added $whom',
    RoomEvent.removed when message.from.startsWith('org:') =>
      '$whom left $group: $whom ${message.who.length == 1 ? 'is' : 'are'} '
          'no longer in ${rooms.org ?? 'your organization'}.',
    RoomEvent.removed => '$by removed $whom',
    RoomEvent.left => '$by left',
    RoomEvent.admin => '$by made $whom an admin',
    RoomEvent.member => '$by removed $whom as an admin',
    RoomEvent.none => message.text,
  };
}

/// Someone's picture: their name's initials on a gradient their principal
/// picks, the way People draws a person.
class RoomPersonAvatar extends StatelessWidget {
  const RoomPersonAvatar({super.key, required this.person, this.size = 24});

  final RoomPerson person;
  final double size;

  @override
  Widget build(BuildContext context) => PersonAvatar(
    person: peopleAvatarOf(person.shown, person.who),
    size: size * glyphGrowth(context, size: size).clamp(1.0, 1.6),
  );
}

/// The Members button's glyph: Lucide's users, growing with the text.
Widget membersGlyph(BuildContext context, Color color, {double size = 18}) =>
    glyphWithText(
      context,
      ExtensionGlyph(icon: 'users', name: 'Members', color: color, size: size),
      size: size,
    );

class RoomView extends StatefulWidget {
  const RoomView({
    super.key,
    required this.rooms,
    required this.roomId,
    this.close,
    this.onLeft,
    this.typing = false,
  });

  final Rooms rooms;
  final String roomId;

  /// Back on a phone; null where the group fills a pane.
  final VoidCallback? close;

  /// The person left it: what shows next. Back on a phone.
  final VoidCallback? onLeft;

  /// The cursor goes in its box at once (a group just made).
  final bool typing;

  @override
  State<RoomView> createState() => _RoomViewState();
}

class _RoomViewState extends State<RoomView> {
  late final RoomThread _thread = widget.rooms.thread(widget.roomId);
  late final _text = TextEditingController(
    text: widget.rooms.drafts[widget.roomId] ?? '',
  );
  final _focus = FocusNode();
  final _scroll = ScrollController();
  late final AppLifecycleListener _lifecycle;

  /// The first message the person hadn't seen when they opened it: "New"
  /// stays above it until it closes.
  int? _firstNew;
  var _atNewest = true;
  var _inFront = true;

  @override
  void initState() {
    super.initState();
    final summary = _thread.summary;
    if (summary != null && summary.unread > 0) {
      _firstNew = summary.seen + 1;
      _revealing = true;
    }
    _text.addListener(_typed);
    _scroll.addListener(_scrolled);
    final state = WidgetsBinding.instance.lifecycleState;
    _inFront = state == null || state == AppLifecycleState.resumed;
    _lifecycle = AppLifecycleListener(
      onStateChange: (state) {
        _inFront = state == AppLifecycleState.resumed;
        _watch();
      },
    );
    _watch();
    if (_thread.loaded) {
      _revealNewSoon();
    } else {
      unawaited(_thread.load().then((_) => _revealNewSoon()));
    }
  }

  final _newLine = GlobalKey(debugLabel: 'new line');
  var _revealTries = 0;

  /// Finding "New" on opening: nothing counts as seen meanwhile.
  var _revealing = false;

  void _revealed() {
    if (!mounted) return;
    _revealing = false;
    _scrolled();
    _watch();
  }

  /// Opened with something new, it shows from "New" down rather than at
  /// the bottom: the list built far enough up to reach it, then scrolled
  /// to put it near the top.
  void _revealNewSoon() {
    if (!mounted) return;
    if (_firstNew == null || !_thread.messages.any((m) => m.seq == _firstNew)) {
      return _revealed();
    }
    WidgetsBinding.instance.addPostFrameCallback((_) => _revealNew());
  }

  void _revealNew() {
    if (!mounted) return;
    if (!_scroll.hasClients || _revealTries++ > 40) return _revealed();
    final line = _newLine.currentContext;
    if (line != null) {
      unawaited(
        Scrollable.ensureVisible(
          line,
          alignment: 0.95,
          duration: Duration.zero,
        ).then((_) => _revealed()),
      );
      return;
    }
    final position = _scroll.position;
    if (position.pixels >= position.maxScrollExtent) return _revealed();
    _scroll.jumpTo(
      math.min(
        position.maxScrollExtent,
        position.pixels + position.viewportDimension * 0.8,
      ),
    );
    WidgetsBinding.instance.addPostFrameCallback((_) => _revealNew());
  }

  /// Seen goes to the host only while the newest message is on screen in
  /// the window in front: not merely because the group opened.
  void _watch() {
    final watching = _atNewest && _inFront && !_revealing;
    if (watching == _thread.watching) return;
    _thread.watching = watching;
    if (watching) unawaited(_thread.markSeen());
  }

  void _scrolled() {
    // Reversed: the newest sits at offset 0, on screen while the list
    // hasn't moved up past most of the window.
    final atNewest = _scroll.offset <= _scroll.position.viewportDimension - 80;
    if (atNewest == _atNewest) return;
    _atNewest = atNewest;
    _watch();
  }

  void _typed() {
    setState(() {});
    if (_text.text.isEmpty) {
      widget.rooms.drafts.remove(widget.roomId);
    } else {
      widget.rooms.drafts[widget.roomId] = _text.text;
    }
  }

  @override
  void dispose() {
    _lifecycle.dispose();
    _thread.watching = false;
    _thread.release();
    _text.dispose();
    _focus.dispose();
    _scroll.dispose();
    super.dispose();
  }

  bool get _tooLong => _text.text.trim().characters.length > roomTextLimit;

  bool get _canSend =>
      !_thread.gone && _text.text.trim().isNotEmpty && !_tooLong;

  Future<void> _send() async {
    if (!_canSend) return;
    final text = _text.text.trim();
    _text.clear();
    unawaited(Haptics.light());
    if (_scroll.hasClients) _scroll.jumpTo(0);
    await _thread.post(text);
  }

  String get _placeholder =>
      _title.isEmpty ? 'Message' : 'Message ${nameInText(_title)}';

  String get _title {
    final summary = _thread.summary;
    return summary == null ? '' : widget.rooms.title(summary);
  }

  int get _count => _thread.members.isNotEmpty
      ? _thread.members.length
      : _thread.summary?.members ?? 0;

  Future<void> _members() async {
    final left = await showMembers(context, widget.rooms, _thread, _title);
    if (left && mounted) (widget.onLeft ?? widget.close)?.call();
  }

  bool get _unreachable =>
      widget.rooms.problem?.code == RoomRefusal.unreachable ||
      _thread.problem?.code == RoomRefusal.unreachable;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([_thread, widget.rooms]),
    builder: (context, _) => _build(context),
  );

  Widget _build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final phone = widget.close != null;
    final problem = _thread.problem;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (phone) _phoneHeader(type, palette) else _header(type, palette),
        if (_unreachable && !_thread.gone)
          Padding(
            padding: const EdgeInsets.fromLTRB(Space.l, Space.s, Space.l, 0),
            child: Text(
              unreachableText(widget.rooms),
              textAlign: TextAlign.center,
              style: type.caption.copyWith(color: palette.textMuted),
            ),
          ),
        Expanded(
          child: _thread.gone
              ? Center(
                  child: Padding(
                    padding: const EdgeInsets.all(Space.xl),
                    child: Text(
                      roomProblemText(const RoomRefusal('no_room')),
                      textAlign: TextAlign.center,
                      style: type.body.copyWith(color: palette.textMuted),
                    ),
                  ),
                )
              : _messages(type, palette),
        ),
        if (!_thread.gone &&
            problem != null &&
            _thread.loaded &&
            problem.code != RoomRefusal.unreachable)
          Padding(
            padding: const EdgeInsets.fromLTRB(Space.l, Space.xs, Space.l, 0),
            child: Text(
              roomProblemText(problem),
              style: type.caption.copyWith(color: palette.danger),
            ),
          ),
        if (!_thread.gone) ...[
          if (!phone) Container(height: 1, color: palette.hairline),
          if (phone)
            _phoneComposer(type, palette)
          else
            Padding(
              padding: const EdgeInsets.all(Space.m),
              child: _composer(type, palette),
            ),
        ],
      ],
    );
  }

  Widget _membersButton(Palette palette, {required bool touch}) => touch
      ? HeaderButton(
          label: 'Members',
          onTap: () => unawaited(_members()),
          glyph: (color) => membersGlyph(context, color, size: 20),
        )
      : HoverCard(
          card: (context) => const Text('Members'),
          child: Semantics(
            button: true,
            label: 'Members',
            excludeSemantics: true,
            onTap: () => unawaited(_members()),
            child: Pressable(
              onTap: () => unawaited(_members()),
              builder: (context, hovered) => Container(
                width: 28,
                height: 28,
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  color: hovered ? palette.hover : null,
                  borderRadius: BorderRadius.circular(Radii.control),
                ),
                child: membersGlyph(
                  context,
                  hovered ? palette.text : palette.textMuted,
                ),
              ),
            ),
          ),
        );

  Widget _header(TypeScale type, Palette palette) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Padding(
        padding: const EdgeInsets.fromLTRB(Space.l, Space.s, Space.m, Space.s),
        child: Row(
          children: [
            Expanded(
              child: Text.rich(
                TextSpan(
                  children: [
                    TextSpan(
                      text: nameInText(_title),
                      style: type.emphasis.copyWith(color: palette.text),
                    ),
                    TextSpan(
                      text: ' · ${peopleCount(_count)}',
                      style: type.body.copyWith(color: palette.textMuted),
                    ),
                  ],
                ),
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
              ),
            ),
            const SizedBox(width: Space.s),
            _membersButton(palette, touch: false),
          ],
        ),
      ),
      Container(height: 1, color: palette.hairline),
    ],
  );

  Widget _phoneHeader(TypeScale type, Palette palette) => PhoneHeader(
    leading: HeaderButton.back(onTap: widget.close!),
    onTitleTap: () => unawaited(_members()),
    titleLabel: 'Members',
    title: Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      mainAxisSize: MainAxisSize.min,
      children: [
        Text(
          nameInText(_title),
          style: type.emphasis.copyWith(color: palette.text),
        ),
        Text(
          peopleCount(_count),
          style: type.caption.copyWith(color: palette.textMuted),
        ),
      ],
    ),
    trailing: [_membersButton(palette, touch: true)],
  );

  Widget _messages(TypeScale type, Palette palette) {
    final now = DateTime.now();
    final messages = _thread.messages;
    final you = widget.rooms.you;
    bool newDay(int i) =>
        i == 0 ||
        dayLine(messages[i - 1].at, now) != dayLine(messages[i].at, now);
    return ListView(
      controller: _scroll,
      reverse: true,
      padding: const EdgeInsets.all(Space.l),
      children: [
        // Reversed: the newest first, at the bottom.
        for (final message in _thread.outgoing.reversed)
          _Outgoing(
            key: ValueKey('room-outgoing:${message.id}'),
            message: message,
            onRetry: () => unawaited(_thread.retry(message)),
            onDiscard: () => _thread.discard(message),
          ),
        for (final (i, message) in messages.indexed.toList().reversed) ...[
          if (message.event != RoomEvent.none)
            _QuietLine(
              key: ValueKey('room-event:${message.seq}'),
              text: eventLine(widget.rooms, message, _title),
            )
          else
            _Message(
              key: ValueKey('room-message:${message.seq}'),
              message: message,
              mine: message.from == you,
              // Their picture and name over the first of a run of theirs.
              from:
                  message.from != you &&
                      (newDay(i) ||
                          messages[i - 1].from != message.from ||
                          messages[i - 1].event != RoomEvent.none ||
                          message.seq == _firstNew)
                  ? widget.rooms.person(message.from)
                  : null,
            ),
          if (message.seq == _firstNew) _NewLine(key: _newLine),
          if (newDay(i))
            Padding(
              padding: const EdgeInsets.symmetric(vertical: Space.s),
              child: Center(
                child: Text(
                  dayLine(message.at, now),
                  style: type.caption.copyWith(color: palette.textFaint),
                ),
              ),
            ),
        ],
        if (_thread.loaded && messages.isEmpty && _thread.outgoing.isEmpty)
          Center(
            child: Text(
              'No messages in ${nameInText(_title)} yet.',
              textAlign: TextAlign.center,
              style: type.body.copyWith(color: palette.textMuted),
            ),
          ),
        if (!_thread.loaded && !_unreachable)
          Center(
            child: Text(
              _thread.problem != null
                  ? roomProblemText(_thread.problem!)
                  : 'Loading messages…',
              textAlign: TextAlign.center,
              style: type.body.copyWith(color: palette.textMuted),
            ),
          ),
        if (_thread.hasEarlier)
          Center(
            child: Button(
              label: 'Show earlier messages',
              onPressed: () => unawaited(_thread.loadEarlier()),
            ),
          ),
      ],
    );
  }

  Widget? _tooLongLine(TypeScale type, Palette palette) => _tooLong
      ? Text(
          'Too long to send. Messages can be up to 10,000 characters.',
          style: type.caption.copyWith(color: palette.danger),
        )
      : null;

  Widget _phoneComposer(TypeScale type, Palette palette) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    mainAxisSize: MainAxisSize.min,
    children: [
      if (_tooLongLine(type, palette) case final line?)
        Padding(
          padding: const EdgeInsets.fromLTRB(Space.l, Space.xs, Space.l, 0),
          child: line,
        ),
      Padding(
        padding: const EdgeInsets.all(Space.xs),
        child: PhoneComposerRow(
          canSend: _canSend,
          onSend: () => unawaited(_send()),
          field: TextField(
            controller: _text,
            focusNode: _focus,
            autofocus: widget.typing,
            placeholder: _placeholder,
            semanticsLabel: 'Message',
            minLines: 1,
            maxLines: 5,
            bordered: false,
          ),
        ),
      ),
    ],
  );

  Widget _composer(TypeScale type, Palette palette) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Row(
        crossAxisAlignment: CrossAxisAlignment.end,
        children: [
          Expanded(
            child: CallbackShortcuts(
              bindings: {
                const SingleActivator(LogicalKeyboardKey.enter): _send,
              },
              child: TextField(
                controller: _text,
                focusNode: _focus,
                autofocus: widget.typing,
                placeholder: _placeholder,
                semanticsLabel: 'Message',
                minLines: 1,
                maxLines: 6,
              ),
            ),
          ),
          const SizedBox(width: Space.s),
          Button(
            label: 'Send',
            primary: true,
            onPressed: _canSend ? _send : null,
          ),
        ],
      ),
      if (_tooLongLine(type, palette) case final line?)
        Padding(
          padding: const EdgeInsets.only(top: Space.xs),
          child: line,
        ),
    ],
  );
}

/// "New", in the signal color over a hairline of it, above the first
/// message the person hadn't seen.
class _NewLine extends StatelessWidget {
  const _NewLine({super.key});

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Padding(
      padding: const EdgeInsets.only(top: Space.m),
      child: Row(
        children: [
          Expanded(child: Container(height: 1, color: palette.signal)),
          Padding(
            padding: const EdgeInsets.symmetric(horizontal: Space.s),
            child: Text(
              'New',
              style: type.caption.copyWith(color: palette.signal),
            ),
          ),
          Expanded(child: Container(height: 1, color: palette.signal)),
        ],
      ),
    );
  }
}

/// A change in who's in it, centred and quiet.
class _QuietLine extends StatelessWidget {
  const _QuietLine({super.key, required this.text});

  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(vertical: Space.s),
    child: Text(
      text,
      textAlign: TextAlign.center,
      style: TypeScale.of(context).caption
          .copyWith(color: Palette.of(context).textFaint),
    ),
  );
}

/// A message from the host: the person's own on the right, filled; others'
/// on the left, under their picture and name at the start of a run.
class _Message extends StatelessWidget {
  const _Message({
    super.key,
    required this.message,
    required this.mine,
    this.from,
  });

  final RoomMessage message;
  final bool mine;
  final RoomPerson? from;

  static const _avatar = 24.0;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final bubble = Bubble(
      color: mine ? palette.signal : palette.selected,
      outgoing: mine,
      sentMs: message.at,
      timeColor: mine ? const Color(0xB3FFFFFF) : null,
      child: Text(
        mine ? message.text : proseCodes(message.text),
        style: type.body.copyWith(
          color: mine ? const Color(0xFFFFFFFF) : palette.text,
        ),
      ),
    );
    if (mine) {
      return Padding(
        padding: const EdgeInsets.only(top: Space.xs),
        child: Align(alignment: Alignment.centerRight, child: bubble),
      );
    }
    final from = this.from;
    return Padding(
      padding: EdgeInsets.only(top: from != null ? Space.m : Space.xs),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(
            width:
                _avatar * glyphGrowth(context, size: _avatar).clamp(1.0, 1.6),
            child: from == null
                ? null
                : RoomPersonAvatar(person: from, size: _avatar),
          ),
          const SizedBox(width: Space.s),
          Flexible(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (from != null)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 2),
                    child: Text(
                      nameInText(from.shown),
                      style: type.caption.copyWith(
                        color: palette.textMuted,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                bubble,
              ],
            ),
          ),
        ],
      ),
    );
  }
}

/// What the person sent that the host hasn't taken: faded with Sending…
/// while it goes; lost or refused, why, with Try again (and Remove).
class _Outgoing extends StatelessWidget {
  const _Outgoing({
    super.key,
    required this.message,
    required this.onRetry,
    required this.onDiscard,
  });

  final RoomOutgoing message;
  final VoidCallback onRetry;
  final VoidCallback onDiscard;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final problem = message.problem;
    final line = switch (problem?.code) {
      null => 'Sending…',
      RoomRefusal.unreachable =>
        "Couldn't confirm it was sent. Try again: it won't be sent twice.",
      _ => roomProblemText(problem!),
    };
    return Padding(
      padding: const EdgeInsets.only(top: Space.xs),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.end,
        children: [
          Opacity(
            opacity: 0.6,
            child: Bubble(
              color: palette.signal,
              outgoing: true,
              child: Text(
                message.text,
                style: type.body.copyWith(color: const Color(0xFFFFFFFF)),
              ),
            ),
          ),
          Padding(
            padding: const EdgeInsets.symmetric(
              horizontal: Space.m,
              vertical: 2,
            ),
            child: Text(
              line,
              textAlign: TextAlign.end,
              style: type.caption.copyWith(
                color: problem == null ? palette.textFaint : palette.textMuted,
              ),
            ),
          ),
          if (problem != null && problem.code != 'no_room')
            Wrap(
              spacing: Space.s,
              children: [
                if (problem.code != 'too_many')
                  Button(label: 'Remove', onPressed: onDiscard),
                Button(label: 'Try again', onPressed: onRetry),
              ],
            ),
        ],
      ),
    );
  }
}
