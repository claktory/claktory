import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'characters/character.dart' show AgentCharacter;
import 'chats.dart' show ChatGlyph;
import 'claktory_identity.dart' show claktoryNameInText;
import 'controls.dart';
import 'identity.dart';
import 'mobile/device.dart' show hardwareKeyboard;
import 'mobile/drawer.dart' show PhoneDrawerHost, largeText;
import 'mobile/metrics.dart';
import 'needs_you_focus.dart' show focusModeOf, setFocusMode;
import 'pipes.dart'
    show PortalGlyph, pipeColor, pipeLead, pipeStatus, pipeWaitingAll;
import 'places_search.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'settings_search.dart' show SearchableSection;
import 'settings_view.dart' show settingsSectionsOf;
import 'sidebar.dart' show foundMenu, openFound;
import 'usage_wait.dart' show agentWaitLine;
import 'waiting.dart';

/// Search, over the window: whether its box is open. One for the app, as
/// the window has one box; [openSearch] and the keys open it.
abstract final class PlaceSearch {
  static final _open = ValueNotifier(false);

  /// Whether the box shows.
  static ValueListenable<bool> get open => _open;

  static void show() => _open.value = true;

  static void close() => _open.value = false;
}

/// Opens Search's box over the window, the cursor in it: the sidebar's
/// Search, ⌘K (Ctrl K), ⌥⌘F, View › Search…, an iPad's command. In a
/// phone's layout (an iPad's narrow window too) there's no box: the drawer
/// comes out with the cursor in its own search field.
void openSearch(BuildContext context) {
  if (isPhoneLayout(context)) {
    PhoneDrawerHost.search();
    return;
  }
  PlaceSearch.show();
}

/// Closes Search's box, as Esc does.
void closeSearch() => PlaceSearch.close();

/// The keys that open Search, wherever the keys are (a field's or
/// nothing's): ⌘K, or Ctrl K on Windows and Linux, and ⌥⌘F, the sidebar
/// search's key before it. Not under a dialog, nor a page opened over the
/// window.
class SearchKeys extends StatefulWidget {
  const SearchKeys({super.key, required this.child});

  final Widget child;

  @override
  State<SearchKeys> createState() => _SearchKeysState();
}

class _SearchKeysState extends State<SearchKeys> {
  @override
  void initState() {
    super.initState();
    HardwareKeyboard.instance.addHandler(_key);
  }

  @override
  void dispose() {
    HardwareKeyboard.instance.removeHandler(_key);
    super.dispose();
  }

  bool _key(KeyEvent event) {
    if (event is! KeyDownEvent || !mounted) return false;
    if (!searchKeyOpens(event, HardwareKeyboard.instance)) return false;
    if (modalOpen || ModalRoute.of(context)?.isCurrent == false) return false;
    openSearch(context);
    return true;
  }

  @override
  Widget build(BuildContext context) => widget.child;
}

/// Whether [event], with [keys] held, opens Search: ⌘K on Apple's
/// systems, Ctrl K elsewhere, and ⌥⌘F on a Mac or an iPad.
@visibleForTesting
bool searchKeyOpens(KeyEvent event, HardwareKeyboard keys) {
  final apple =
      defaultTargetPlatform == TargetPlatform.macOS ||
      defaultTargetPlatform == TargetPlatform.iOS;
  final command = apple ? keys.isMetaPressed : keys.isControlPressed;
  final other = apple ? keys.isControlPressed : keys.isMetaPressed;
  if (!command || other || keys.isShiftPressed) return false;
  if (event.logicalKey == LogicalKeyboardKey.keyK) return !keys.isAltPressed;
  return apple &&
      keys.isAltPressed &&
      event.logicalKey == LogicalKeyboardKey.keyF;
}

/// [builder] with whether there's a keyboard to press keys on: a
/// computer, or a touch screen with one attached, following it as it's
/// attached or taken away.
Widget withKeys(
  BuildContext context,
  Widget Function(BuildContext context, bool keys) builder,
) => touchFirst(context)
    ? ValueListenableBuilder<bool>(
        valueListenable: hardwareKeyboard,
        builder: (context, attached, _) => builder(context, attached),
      )
    : builder(context, true);

/// What the Search key reads on this system: "⌘K", or "Ctrl K".
String get searchKeyLabel =>
    defaultTargetPlatform == TargetPlatform.macOS ||
        defaultTargetPlatform == TargetPlatform.iOS
    ? '⌘K'
    : 'Ctrl K';

/// The window with Search's box over it while it's open: dimmed under it,
/// a click there or Esc closing it and putting the keys back where they
/// were.
class SearchLayer extends StatefulWidget {
  const SearchLayer({super.key, required this.child});

  final Widget child;

  @override
  State<SearchLayer> createState() => _SearchLayerState();
}

class _SearchLayerState extends State<SearchLayer> {
  /// What had the keys as the box opened.
  FocusNode? _before;

  @override
  void initState() {
    super.initState();
    PlaceSearch.open.addListener(_changed);
    if (PlaceSearch.open.value) _before = FocusManager.instance.primaryFocus;
  }

  @override
  void dispose() {
    PlaceSearch.open.removeListener(_changed);
    super.dispose();
  }

  void _changed() {
    if (PlaceSearch.open.value) _before = FocusManager.instance.primaryFocus;
    setState(() {});
  }

  /// Esc, or a click beside the box: the keys go back where they were.
  void _dismiss() {
    final before = _before;
    _before = null;
    PlaceSearch.close();
    if (before != null && before.context?.mounted == true) {
      before.requestFocus();
    }
  }

  void _open(Found found) {
    _before = null;
    PlaceSearch.close();
    // What it opens shows in the window, under focus mode.
    final backend = AppScope.of(context);
    if (focusModeOf(backend).value) setFocusMode(backend, false);
    openFound(context, found);
  }

  @override
  Widget build(BuildContext context) => Stack(
    children: [
      Positioned.fill(child: widget.child),
      if (PlaceSearch.open.value)
        Positioned.fill(
          child: _SearchOverlay(onDismiss: _dismiss, onOpen: _open),
        ),
    ],
  );
}

class _SearchOverlay extends StatelessWidget {
  const _SearchOverlay({required this.onDismiss, required this.onOpen});

  final VoidCallback onDismiss;
  final ValueChanged<Found> onOpen;

  @override
  Widget build(BuildContext context) {
    final size = MediaQuery.sizeOf(context);
    final keyboard = MediaQuery.viewInsetsOf(context).bottom;
    return TweenAnimationBuilder<double>(
      tween: Tween(begin: 0, end: 1),
      duration: MediaQuery.disableAnimationsOf(context)
          ? Duration.zero
          : Motion.fast,
      curve: Curves.easeOut,
      builder: (context, t, child) => Opacity(opacity: t, child: child),
      child: Stack(
        children: [
          Positioned.fill(
            child: GestureDetector(
              onTap: onDismiss,
              child: const ColoredBox(color: Color(0x33000000)),
            ),
          ),
          // A sixth of the way down, as wide as reads well; above an
          // on-screen keyboard.
          Positioned(
            top: size.height * 0.16,
            left: 0,
            right: 0,
            bottom: keyboard + Space.xl,
            child: Align(
              alignment: Alignment.topCenter,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: Space.l),
                child: ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 640),
                  child: SearchBox(onDismiss: onDismiss, onOpen: onOpen),
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// Search's box: the field, then what it finds by kind (or, before
/// anything's typed, the places opened last), and along its foot the
/// Claktory it searches and its keys. ↑ and ↓ choose, Return opens, Esc
/// closes.
class SearchBox extends StatefulWidget {
  const SearchBox({super.key, required this.onDismiss, required this.onOpen});

  final VoidCallback onDismiss;
  final ValueChanged<Found> onOpen;

  /// What the field says before anything's typed.
  static const placeholder = 'Search agents, projects, chats and settings';

  @override
  State<SearchBox> createState() => _SearchBoxState();
}

class _SearchBoxState extends State<SearchBox> {
  final _words = TextEditingController();
  final _focus = FocusNode(debugLabel: 'Search');
  final _scroll = ScrollController();

  /// The row chosen, among those listed; the first as the words change.
  var _chosen = 0;
  String _chosenFor = '';

  /// Each row's place, to keep the chosen one in view.
  final _rowKeys = <String, GlobalKey>{};

  @override
  void initState() {
    super.initState();
    _words.addListener(_typed);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _focus.requestFocus();
    });
  }

  @override
  void dispose() {
    _words.dispose();
    _focus.dispose();
    _scroll.dispose();
    super.dispose();
  }

  void _typed() {
    if (_words.text == _chosenFor) return;
    setState(() {
      _chosenFor = _words.text;
      _chosen = 0;
    });
    if (_scroll.hasClients) _scroll.jumpTo(0);
  }

  void _step(int by, int count) {
    if (count == 0) return;
    setState(() => _chosen = (_chosen + by).clamp(0, count - 1));
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final place = _rowKeys['$_chosen']?.currentContext;
      if (place != null) {
        Scrollable.ensureVisible(
          place,
          alignmentPolicy: by > 0
              ? ScrollPositionAlignmentPolicy.keepVisibleAtEnd
              : ScrollPositionAlignmentPolicy.keepVisibleAtStart,
        );
      }
    });
  }

  /// The chosen row's menu, from the keyboard.
  void _menu(int chosen) {
    final row = _rowKeys['$chosen']?.currentState;
    if (row is _FoundRowState) row.keyMenu();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.workspace,
      builder: (context, _) {
        final workspace = backend.workspace.workspace;
        final settingsSections = settingsSectionsOf(context, workspace);
        final settings = [for (final each in settingsSections) each.searchable];
        final settingsGlyphs = {
          for (final each in settingsSections) each.id: each.glyph,
        };
        List<(String, List<Found>)> sectionsFor(String words) => words.isEmpty
            ? [
                if (searchRecents(workspace, settings) case final recent
                    when recent.isNotEmpty)
                  ('Recent', recent),
              ]
            : [
                for (final group in findPlaces(
                  workspace,
                  words,
                  settings: settings,
                ))
                  (group.title, group.found),
              ];
        final words = _words.text.trim();
        final sections = sectionsFor(words);
        final rows = [for (final (_, found) in sections) ...found];
        final chosen = rows.isEmpty ? -1 : _chosen.clamp(0, rows.length - 1);
        // From the words as they are now: Return can come before the
        // list shows the last letter typed.
        void open() {
          final now = [
            for (final (_, found) in sectionsFor(_words.text.trim())) ...found,
          ];
          if (now.isNotEmpty) {
            widget.onOpen(now[_chosen.clamp(0, now.length - 1)]);
          }
        }

        var index = 0;
        final list = <Widget>[];
        for (final (title, found) in sections) {
          list.add(_Heading(title));
          for (final each in found) {
            final at = index++;
            list.add(
              FoundRow(
                key: _rowKeys.putIfAbsent('$at', GlobalKey.new),
                found: each,
                glyph: settingsGlyphs[each.section],
                selected: at == chosen,
                onHover: () {
                  if (_chosen != at) setState(() => _chosen = at);
                },
                onTap: () => widget.onOpen(each),
                // The menu took the keyboard: back to the field, where
                // Esc and the arrows work.
                onMenuClosed: () {
                  if (mounted) _focus.requestFocus();
                },
              ),
            );
          }
        }
        return Container(
          decoration: BoxDecoration(
            color: palette.canvas,
            borderRadius: BorderRadius.circular(Radii.floating),
            border: Border.all(color: palette.hairline),
            boxShadow: floatingShadow,
          ),
          clipBehavior: Clip.antiAlias,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              CallbackShortcuts(
                bindings: {
                  const SingleActivator(LogicalKeyboardKey.escape):
                      widget.onDismiss,
                  const SingleActivator(LogicalKeyboardKey.arrowDown): () =>
                      _step(1, rows.length),
                  const SingleActivator(LogicalKeyboardKey.arrowUp): () =>
                      _step(-1, rows.length),
                  const SingleActivator(
                    LogicalKeyboardKey.f10,
                    shift: true,
                  ): () =>
                      _menu(chosen),
                  const SingleActivator(LogicalKeyboardKey.contextMenu): () =>
                      _menu(chosen),
                },
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(
                    Space.m,
                    Space.s,
                    Space.s,
                    Space.s,
                  ),
                  child: Row(
                    children: [
                      ExtensionGlyph(
                        icon: 'search',
                        name: 'Search',
                        color: palette.textMuted,
                        size: 16 * glyphGrowth(context),
                      ),
                      const SizedBox(width: Space.s),
                      Expanded(
                        child: TextField(
                          controller: _words,
                          focusNode: _focus,
                          bordered: false,
                          placeholder: SearchBox.placeholder,
                          semanticsLabel: 'Search',
                          textInputAction: TextInputAction.go,
                          onSubmitted: (_) => open(),
                          style: type.body.copyWith(
                            color: palette.text,
                            fontSize: type.body.fontSize! + 2,
                          ),
                        ),
                      ),
                      // Without a keyboard a tap beside the box closes it.
                      withKeys(
                        context,
                        (context, keys) => keys
                            ? Padding(
                                padding: const EdgeInsets.only(left: Space.s),
                                // A button of its own, never part of the
                                // field's name.
                                child: Semantics(
                                  container: true,
                                  button: true,
                                  label: 'Close',
                                  excludeSemantics: true,
                                  onTap: widget.onDismiss,
                                  child: Pressable(
                                    onTap: widget.onDismiss,
                                    builder: (context, hovered) =>
                                        const _Keycap('esc'),
                                  ),
                                ),
                              )
                            : const SizedBox.shrink(),
                      ),
                    ],
                  ),
                ),
              ),
              Container(height: 1, color: palette.hairline),
              Flexible(
                child: rows.isEmpty
                    ? Padding(
                        padding: const EdgeInsets.all(Space.m),
                        child: Text(
                          words.isEmpty
                              ? 'Places you open show here.'
                              : 'Nothing matches “$words”.',
                          style: type.body.copyWith(color: palette.textMuted),
                        ),
                      )
                    : ListView(
                        controller: _scroll,
                        shrinkWrap: true,
                        padding: const EdgeInsets.all(Space.xs),
                        children: list,
                      ),
              ),
              Container(height: 1, color: palette.hairline),
              _Foot(name: claktoryNameInText(backend)),
            ],
          ),
        );
      },
    );
  }
}

/// The places opened last on this Claktory, newest first, as Search lists
/// them before anything's typed: none until the Claktory keeps them.
List<Found> searchRecents(
  Workspace workspace,
  List<SearchableSection> settings,
) => const [];

/// A small heading over a kind of result ("Agents"), or the recents.
class _Heading extends StatelessWidget {
  const _Heading(this.title);

  final String title;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Padding(
      padding: const EdgeInsets.fromLTRB(Space.s, Space.s, Space.s, Space.xs),
      child: Semantics(
        header: true,
        child: Text(
          title,
          style: TypeScale.of(context).caption
              .copyWith(color: palette.textFaint, fontWeight: FontWeight.w500),
        ),
      ),
    );
  }
}

/// One thing Search found: an agent's face, or a glyph for its kind; its
/// name, the letters typed bold, over its role · project or its kind; an
/// agent's id and what waits on it; chosen, what Return does. As tall as a
/// finger where touch comes first.
class FoundRow extends StatefulWidget {
  const FoundRow({
    super.key,
    required this.found,
    required this.selected,
    required this.onTap,
    this.onHover,
    this.onMenuClosed,
    this.glyph,
  });

  final Found found;

  /// A Settings result's section's glyph, drawn in the color given.
  final Widget Function(Color color)? glyph;
  final bool selected;
  final VoidCallback onTap;
  final VoidCallback? onHover;

  /// Told when its menu has closed, and whatever the menu opened after.
  final VoidCallback? onMenuClosed;

  /// What Return does on [found], shown on its row when it's chosen.
  static String actionOf(Found found) =>
      found.kind == FoundKind.agent || found.kind == FoundKind.chat
      ? 'Message'
      : 'Open';

  @override
  State<FoundRow> createState() => _FoundRowState();
}

class _FoundRowState extends State<FoundRow> {
  Offset? _downAt;
  PointerDeviceKind? _downKind;

  /// Its menu, as its row in the tree has, where it has one: a right
  /// click's at the pointer, a finger's as a sheet.
  void _pointerMenu() {
    final touch =
        _downKind == PointerDeviceKind.touch ||
        _downKind == PointerDeviceKind.stylus;
    _showMenu(touch ? null : _downAt);
  }

  void _showMenu(Offset? at) {
    final menu = foundMenu(context, widget.found);
    if (menu == null) return;
    final closed = widget.onMenuClosed;
    unawaited(menu(at).whenComplete(() => closed?.call()));
  }

  /// From the keyboard (⇧F10, the menu key): under the row's start.
  void keyMenu() {
    final box = context.findRenderObject();
    _showMenu(
      box is RenderBox && box.hasSize
          ? box.localToGlobal(Offset(Space.l, box.size.height))
          : null,
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final metrics = Metrics.of(context);
    final found = widget.found;
    final selected = widget.selected;
    final onTap = widget.onTap;
    final hasMenu = foundMenu(context, found) != null;
    final workspace = AppScope.of(context).workspace.workspace;
    // What its row in the tree says first, in place of its detail: an agent
    // waiting on a usage limit or a computer, a pipe's state.
    final said = switch (found.item) {
      final Agent agent => agentWaitLine(agent, workspace),
      final Pipe pipe => pipeStatus(pipe, lead: pipeLead(workspace, pipe)),
      _ => '',
    };
    final shown = said.isEmpty ? found.detail : said;
    final waiting = switch (found.item) {
      final Agent agent => waitingIn([agent]),
      final Pipe pipe => pipeWaitingAll(workspace, pipe),
      _ => 0,
    };
    // At large text sizes names and details wrap rather than being cut.
    final large = largeText(context);
    final int? lines = large ? null : 1;
    final overflow = large ? null : TextOverflow.ellipsis;
    final glyphColor = palette.textMuted;
    final face = _face * glyphGrowth(context, size: _face);
    final Widget glyph = switch (found.item) {
      final Agent agent => AgentCharacter(agent: agent, size: face),
      Project() => FolderGlyph(color: glyphColor),
      final Pipe pipe => PortalGlyph(
        color: pipe.state == PipeState.PIPE_STATE_CLOSED
            ? palette.textFaint
            : pipeColor,
      ),
      Chat() => ChatGlyph(color: glyphColor),
      AppInfo() => ExtensionGlyph(
        icon: 'layout-grid',
        name: 'App',
        color: glyphColor,
      ),
      _ when found.kind == FoundKind.needsYou => ExtensionGlyph(
        icon: found.id == needsYouHistoryPlace ? 'history' : 'inbox',
        name: found.label,
        color: glyphColor,
      ),
      _ => widget.glyph?.call(glyphColor) ?? CogGlyph(color: glyphColor),
    };
    final name = type.body.copyWith(color: palette.text);
    final detail = type.caption.copyWith(color: palette.textMuted);
    final row = MouseRegion(
      onEnter: (_) => widget.onHover?.call(),
      child: Semantics(
        button: true,
        selected: selected,
        label: [
          found.label,
          if (shown.isNotEmpty) shown,
          if (waiting > 0) waitingLabel(found.label, waiting),
        ].join(', '),
        excludeSemantics: true,
        onTap: onTap,
        onLongPress: hasMenu ? keyMenu : null,
        child: Pressable(
          onTap: onTap,
          onSecondaryTap: hasMenu ? _pointerMenu : null,
          builder: (context, hovered) => Container(
            constraints: BoxConstraints(
              minHeight: metrics.phone ? metrics.touch : 40,
            ),
            padding: const EdgeInsets.symmetric(
              horizontal: Space.s,
              vertical: Space.xs,
            ),
            decoration: BoxDecoration(
              color: selected ? palette.selected : const Color(0x00000000),
              borderRadius: BorderRadius.circular(Radii.control),
            ),
            child: Row(
              children: [
                SizedBox.square(
                  dimension: face,
                  child: Center(
                    child: found.item is Agent
                        ? glyph
                        : glyphWithText(context, glyph),
                  ),
                ),
                const SizedBox(width: Space.s),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text.rich(
                        _marked(found.label, found.marks, name),
                        maxLines: lines,
                        overflow: overflow,
                      ),
                      if (shown.isNotEmpty)
                        Text.rich(
                          _marked(
                            shown,
                            said.isEmpty ? found.detailMarks : const [],
                            detail,
                          ),
                          maxLines: lines,
                          overflow: overflow,
                        ),
                      // At large text sizes the id goes under, leaving the
                      // name the row's width.
                      if (large && found.shownId.isNotEmpty)
                        Text(
                          found.shownId,
                          style: type.code.copyWith(color: palette.textFaint),
                        ),
                    ],
                  ),
                ),
                if (!large && found.shownId.isNotEmpty) ...[
                  const SizedBox(width: Space.s),
                  Text(
                    found.shownId,
                    style: type.code.copyWith(color: palette.textFaint),
                  ),
                ],
                if (waiting > 0) ...[
                  const SizedBox(width: Space.s),
                  NeedsYouMark(
                    count: waiting,
                    label: waitingLabel(found.label, waiting),
                  ),
                ],
                // What Return does, where there's a Return to press and
                // room for it.
                if (selected && !large)
                  withKeys(
                    context,
                    (context, keys) => keys
                        ? Padding(
                            padding: const EdgeInsets.only(left: Space.s),
                            child: Text(
                              '↩ ${FoundRow.actionOf(found)}',
                              style: type.caption.copyWith(
                                color: palette.textMuted,
                              ),
                            ),
                          )
                        : const SizedBox.shrink(),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
    return Listener(
      onPointerDown: (event) {
        _downAt = event.position;
        _downKind = event.kind;
      },
      child: hasMenu
          ? GestureDetector(onLongPress: _pointerMenu, child: row)
          : row,
    );
  }
}

/// How big a found row's face or glyph is.
const _face = 24.0;

/// [text] with [marks] bold.
TextSpan _marked(String text, List<TextRange> marks, TextStyle style) {
  final bold = style.copyWith(fontWeight: FontWeight.w600);
  final spans = <TextSpan>[];
  var at = 0;
  for (final mark in marks) {
    final start = mark.start.clamp(at, text.length);
    final end = mark.end.clamp(start, text.length);
    if (start > at) spans.add(TextSpan(text: text.substring(at, start)));
    if (end > start) {
      spans.add(TextSpan(text: text.substring(start, end), style: bold));
    }
    at = end;
  }
  if (at < text.length) spans.add(TextSpan(text: text.substring(at)));
  return TextSpan(style: style, children: spans);
}

/// The box's foot: the Claktory it searches ("In Claktory on Studio"),
/// and its keys.
class _Foot extends StatelessWidget {
  const _Foot({required this.name});

  final String name;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final caption = TypeScale.of(context).caption
        .copyWith(color: palette.textFaint);
    Widget hint(String key, String what) => Padding(
      padding: const EdgeInsets.only(left: Space.m),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          _Keycap(key),
          const SizedBox(width: Space.xs),
          Text(what, style: caption),
        ],
      ),
    );
    return Padding(
      padding: const EdgeInsets.symmetric(
        horizontal: Space.m,
        vertical: Space.s,
      ),
      // Keys that don't fit beside the name go under it rather than past
      // the box's edge.
      child: Wrap(
        alignment: WrapAlignment.spaceBetween,
        crossAxisAlignment: WrapCrossAlignment.center,
        runSpacing: Space.xs,
        children: [
          Text('In Claktory on $name', style: caption),
          // Keys only where there's a keyboard to press them, and room:
          // at large text sizes the Claktory's line alone.
          withKeys(
            context,
            (context, keys) => keys && !largeText(context)
                ? Wrap(
                    crossAxisAlignment: WrapCrossAlignment.center,
                    runSpacing: Space.xs,
                    children: [
                      hint('↑↓', 'move'),
                      hint('↩', 'open'),
                      hint('esc', 'close'),
                    ],
                  )
                : const SizedBox.shrink(),
          ),
        ],
      ),
    );
  }
}

/// A key as the keyboard has it: its letters in a hairline box.
class _Keycap extends StatelessWidget {
  const _Keycap(this.keys);

  final String keys;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final box = Container(
      padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
      decoration: BoxDecoration(
        border: Border.all(color: palette.hairline),
        borderRadius: BorderRadius.circular(4),
      ),
      child: Text(
        keys,
        style: TypeScale.of(context).caption.copyWith(color: palette.textMuted),
      ),
    );
    return ExcludeSemantics(child: box);
  }
}

/// The sidebar's Search, at its top: a field to the eye, saying its key,
/// that opens Search's box.
class SidebarSearchField extends StatelessWidget {
  const SidebarSearchField({super.key});

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final metrics = Metrics.of(context);
    return Semantics(
      button: true,
      label: 'Search',
      hint: touchFirst(context) ? null : searchKeyLabel,
      excludeSemantics: true,
      onTap: () => openSearch(context),
      child: Pressable(
        onTap: () => openSearch(context),
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(minHeight: metrics.control),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.s,
            vertical: Space.xs / 2,
          ),
          decoration: BoxDecoration(
            color: hovered ? palette.hover : null,
            borderRadius: BorderRadius.circular(Radii.control),
            border: Border.all(color: palette.hairline),
          ),
          child: Row(
            children: [
              ExtensionGlyph(
                icon: 'search',
                name: 'Search',
                color: palette.textFaint,
                size: 14 * glyphGrowth(context, size: 14),
              ),
              const SizedBox(width: Space.s),
              Expanded(
                child: Text(
                  'Search',
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TypeScale.of(context).body
                      .copyWith(color: palette.textFaint),
                ),
              ),
              // At the largest text the key has no room beside the word.
              withKeys(
                context,
                (context, keys) => keys && !largeText(context)
                    ? _Keycap(searchKeyLabel)
                    : const SizedBox.shrink(),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
