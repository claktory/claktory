import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart'
    show
        Clipboard,
        ClipboardData,
        PointerEnterEventListener,
        PointerExitEventListener;
import 'package:flutter/widgets.dart';
import 'package:markdown/markdown.dart' as md;

import 'identity.dart';
import 'mentions.dart';
import 'protocol/factory/v1/factory.pb.dart' show Agent;
import 'controls.dart'
    show Button, ExtensionGlyph, HoverCard, ScrolledSelection;
import 'copy_button.dart';
import 'selection.dart' show CopyShape, Unselectable;
import 'mobile/metrics.dart';
import 'mobile/drawer.dart' show largeText;
import 'mobile/navigation.dart';
import 'mobile/needs_you_phone.dart' show phoneThumbRow;
import 'mobile/presentation.dart' show SheetAction, showActions;
import 'pinned_agents.dart' show PointerMenuItem, showPointerMenu;
import 'find.dart' show FindHighlight;
import 'agent_paths.dart' show FilesOf, openAgentFile, pathLike, pathsIn;
import 'loopback_forward.dart' show openLink;
import 'transcript.dart' show AgentTints;

/// Builds one block of rendered text: [span] is all it shows (with its
/// style), [index] its place among the blocks in reading order (from 0,
/// counted afresh each build), and [build] makes the plain widget for a
/// span. A viewer that comments on what it shows (annotations) uses it to
/// know each block's text, paint highlights and find where it is.
typedef MarkdownTextBlock = Widget Function(
  int index,
  TextSpan span,
  Widget Function(TextSpan span) build,
);

/// A Markdown file's own pictures and videos: what shows a picture
/// or video it embeds (`![alt](src)`), and what opens a file it points to.
/// Only where the Markdown is a file (the text viewer); elsewhere, a
/// picture is its words.
abstract class MarkdownFiles {
  /// The block that shows `![alt](src)` in place; null when [src] isn't a
  /// picture or video shown so (on the web, a document, an SVG).
  Widget? embed(String src, String alt);

  /// What opens the file [src] names when its link is clicked; null when
  /// it names no file here (an address on the web, say).
  VoidCallback? opener(BuildContext context, String src);
}

/// Renders agent markdown: paragraphs, headings, lists, quotes, tables,
/// emphasis, inline code, fenced code and links (a click opens them, with
/// [openLink]). Parsing happens in [build], so a streaming entry re-parses
/// at most once per frame however many deltas arrive, and only when its
/// text changed.
class Markdown extends StatefulWidget {
  const Markdown(
    this.text, {
    super.key,
    this.color,
    this.textBlock,
    this.shortLinks = false,
    this.files,
  });

  final String text;

  /// Pictures and videos shown in place, and files opened from it, in a
  /// Markdown file; null where it isn't one.
  final MarkdownFiles? files;

  /// Body text color; `text` by default.
  final Color? color;

  /// Builds each block of text instead of a plain [Text] (see
  /// [MarkdownTextBlock]); null for the plain ones.
  final MarkdownTextBlock? textBlock;

  /// A long bare address shows as its host and "/…" ("dash.cloudflare.com/…"),
  /// the whole of it in a tip while the pointer's on it. For cards' short
  /// texts only (a request's description): copied, the text has the short
  /// form, so never in conversations or viewers.
  final bool shortLinks;

  /// How many times any Markdown has parsed its text, for tests that check
  /// a build with the same text doesn't parse it again.
  @visibleForTesting
  static var parses = 0;

  @override
  State<Markdown> createState() => _MarkdownState();
}

class _MarkdownState extends State<Markdown> {
  late final _links = Links(setState);
  late final _codes = _InlineCodes(this, setState);

  /// The text as last parsed, whether mentions were parsed in it, and what
  /// it parsed to. The renderer only reads the nodes, so a build with the
  /// same text (a change elsewhere in the Workspace) uses them again
  /// rather than parsing a long file once more.
  ({String text, bool mentions, bool file, List<md.Node> nodes})? _parsed;

  /// A Markdown file's HTML (comments, blocks, tags) shows nothing, as
  /// Claktory reads the file when it places comments and changes on what
  /// shows; elsewhere (an agent's words) it shows as written, since a
  /// `<name>` there is usually meant to be read.
  List<md.Node> _parse({required bool mentions}) {
    final file = widget.files != null;
    if (_parsed case final parsed?
        when parsed.mentions == mentions &&
            parsed.file == file &&
            parsed.text == widget.text) {
      return parsed.nodes;
    }
    Markdown.parses++;
    final nodes = md.Document(
      extensionSet: md.ExtensionSet.gitHubFlavored,
      encodeHtml: false,
      blockSyntaxes: [if (file) const _HiddenHtmlBlock()],
      inlineSyntaxes: [
        if (file) _HiddenInlineHtml(),
        if (mentions) MentionSyntax(),
      ],
    ).parse(widget.text);
    _parsed = (text: widget.text, mentions: mentions, file: file, nodes: nodes);
    return nodes;
  }

  /// The whole address of a shortened link, while the pointer's on it.
  final _tip = OverlayPortalController();

  /// The addresses of the links shown short, at the last build.
  final _shortened = <String>{};

  @override
  void initState() {
    super.initState();
    if (widget.shortLinks) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _tip.show();
      });
    }
  }

  @override
  void dispose() {
    _links.dispose();
    _codes.dispose();
    super.dispose();
  }

  /// [href] as a web address that opens; null for anything else.
  static Uri? _web(String href) {
    final url = Uri.tryParse(href);
    if (url == null || !url.hasScheme) return null;
    if (url.scheme != 'http' && url.scheme != 'https') return null;
    return url;
  }

  /// The file a path the agent wrote names, and what opens it; null when
  /// it names none, or isn't known to yet.
  ({String path, VoidCallback open})? _agentFile(String written) {
    final path = FilesOf.file(context, written);
    final agentId = FilesOf.agentOf(context);
    if (path == null || agentId == null) return null;
    return (
      path: path,
      open: () => openAgentFile(context, agentId: agentId, path: path),
    );
  }

  /// A link alone in its paragraph, to [href] with the words [text], as a
  /// button ([OfferedLink]); null when it stays a link: it doesn't open,
  /// or its words are too long for a button.
  Widget? _offer(String href, String text) {
    final web = _web(href);
    if (web != null) {
      if (web.host.isEmpty) return null;
      final host = web.host.startsWith('www.')
          ? web.host.substring(4)
          : web.host;
      final label = _isAddress(text, href) ? 'Open $host' : text;
      if (!_buttonWords(label)) return null;
      return OfferedLink(
        label: label,
        address: href,
        open: () => unawaited(openLink(context, web)),
      );
    }
    final written = _writtenPath(href);
    final file = written == null ? null : _agentFile(written);
    if (file == null) return null;
    final label = text == written || text == href
        ? 'Open ${file.path.split('/').last}'
        : text;
    if (!_buttonWords(label)) return null;
    return OfferedLink(
      label: label,
      address: file.path,
      open: file.open,
      file: true,
    );
  }

  static bool _isAddress(String text, String href) =>
      text == href ||
      'http://$text' == href ||
      'https://$text' == href ||
      '$text/' == href;

  static bool _buttonWords(String label) =>
      label.isNotEmpty &&
      label.length <= offeredLinkMost &&
      !label.contains('\n');

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final textBlock = widget.textBlock;
    final color = widget.color;
    // On a fill (a bubble's white text), links keep the text's color.
    final onFill =
        color != null &&
        color != palette.text &&
        color != palette.textMuted &&
        color != palette.textFaint;
    // Where agents can be mentioned (an agent's conversation, not a chat
    // or a viewer's commented text), "@Kenji" is a tag for Kenji.
    final tints = AgentTints.of(context);
    final mentions =
        textBlock == null && tints != null && tints.agents.isNotEmpty
        ? _Mentions(tints.agents.values, tints.open, onFill ? color : null)
        : null;
    final nodes = _parse(mentions: mentions != null);
    _links.start();
    _codes.start();
    // By touch a link has no underline, and a long press opens its menu;
    // a right click opens it anywhere.
    final touch = touchFirst(context);
    VoidCallback? hold(
      String address,
      VoidCallback open, {
      bool file = false,
    }) => touch
        ? () => unawaited(
            linkMenu(context, address: address, open: open, file: file),
          )
        : null;
    ValueChanged<Offset> menu(
      String address,
      VoidCallback open, {
      bool file = false,
    }) =>
        (at) => unawaited(
          linkMenu(context, address: address, open: open, file: file, at: at),
        );
    LinkLook look(
      String key,
      String address,
      VoidCallback open,
      Color linkColor, {
      bool file = false,
    }) => _links.next(
      key,
      open,
      linkColor,
      underline: !touch,
      hold: hold(address, open, file: file),
      menu: menu(address, open, file: file),
    );
    final renderer = _Renderer(
      palette,
      color ?? palette.text,
      TypeScale.of(context),
      textBlock == null ? null : _Blocks(textBlock),
      (href) {
        final url = _web(href);
        if (url == null) return null;
        return look(
          href,
          href,
          () => openLink(context, url),
          onFill ? color : palette.link,
        );
      },
      widget.shortLinks ? (_shortened..clear()) : null,
      mentions,
      // What a find in the conversation marks, from the next build after
      // it searches.
      (span) => FindHighlight.mark(context, span),
      widget.files,
      widget.files == null
          ? null
          : (src) {
              final open = widget.files!.opener(context, src);
              if (open == null) return null;
              return look(src, src, open, palette.link, file: true);
            },
      _codes.next,
      (written) {
        final path = _agentFile(written);
        if (path == null) return null;
        return look(
          'file:${path.path}',
          path.path,
          path.open,
          onFill ? color : palette.link,
          file: true,
        );
      },
      // An offered link is a button, but not in a file's text (its
      // comments are placed on its words) or on a bubble's fill.
      textBlock != null || onFill ? null : _offer,
    );
    final blocks = renderer.blocks(nodes);
    _links.finish();
    _codes.finish();
    // Copied, its blocks are paragraphs: a blank line between them.
    final column = OverlayPortal(
      controller: _codes.layer,
      overlayChildBuilder: _codes.buildLayer,
      child: Listener(
        onPointerDown: _codes.down,
        child: CopyShape(
          separator: '\n\n',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: blocks,
          ),
        ),
      ),
    );
    if (!widget.shortLinks) return column;
    return OverlayPortal(
      controller: _tip,
      overlayChildBuilder: _buildTip,
      child: column,
    );
  }

  /// The hovered short link's whole address, below the pointer (above it
  /// near the bottom), like a [HoverCard]'s card: after a moment, so it
  /// doesn't flash as the pointer passes by.
  Widget _buildTip(BuildContext context) {
    final href = _links.hoveredKey;
    final at = _links.hoveredAt;
    final overlay = Overlay.maybeOf(context)?.context.findRenderObject();
    if (href == null ||
        at == null ||
        !_shortened.contains(href) ||
        overlay is! RenderBox ||
        !overlay.hasSize) {
      return const SizedBox.shrink();
    }
    return _tipCard(context, overlay.globalToLocal(at), href, href);
  }
}

/// A tip at [at] (in the overlay's coordinates), as a [HoverCard]'s card
/// looks: after a moment, so it doesn't flash as the pointer passes by.
Widget _tipCard(BuildContext context, Offset at, Object key, String text) {
  final palette = Palette.of(context);
  return IgnorePointer(
    child: CustomSingleChildLayout(
      delegate: _TipLayout(at),
      child: TweenAnimationBuilder<double>(
        key: ValueKey(key),
        tween: Tween(begin: 0, end: 1),
        duration: const Duration(milliseconds: 300) + Motion.fast,
        curve: const Interval(0.7, 1, curve: Curves.easeOut),
        builder: (context, t, child) => Opacity(opacity: t, child: child),
        child: Container(
          constraints: const BoxConstraints(maxWidth: 320),
          padding: const EdgeInsets.all(Space.m),
          decoration: BoxDecoration(
            color: palette.sidebar,
            borderRadius: BorderRadius.circular(Radii.panel),
            border: Border.all(color: palette.hairline),
            boxShadow: floatingShadow,
          ),
          child: Text(
            text,
            style: TextStyles.body.copyWith(color: palette.text),
          ),
        ),
      ),
    ),
  );
}

/// A tip's place: just below [pointer], or above it where there's no room
/// below, kept inside the window.
class _TipLayout extends SingleChildLayoutDelegate {
  _TipLayout(this.pointer);

  final Offset pointer;

  @override
  BoxConstraints getConstraintsForChild(BoxConstraints constraints) =>
      constraints.loosen();

  @override
  Offset getPositionForChild(Size size, Size childSize) {
    const margin = Space.s;
    const below = 18.0;
    var top = pointer.dy + below;
    if (top + childSize.height > size.height - margin) {
      top = pointer.dy - Space.s - childSize.height;
    }
    final left = pointer.dx.clamp(
      margin,
      math.max(margin, size.width - margin - childSize.width).toDouble(),
    );
    return Offset(left, math.max(margin, top));
  }

  @override
  bool shouldRelayout(_TipLayout old) => old.pointer != pointer;
}

/// How a long bare address shows short: "dash.cloudflare.com/…" for
/// `https://dash.cloudflare.com/profile/api-tokens`; null when [text] isn't
/// the address itself, or is short enough to show whole.
String? shortAddress(String text, String href) {
  if (text.length <= 30) return null;
  final bare =
      text == href ||
      'http://$text' == href ||
      'https://$text' == href ||
      '$text/' == href;
  if (!bare) return null;
  final url = Uri.tryParse(href);
  if (url == null || url.host.isEmpty) return null;
  final host = url.host.startsWith('www.') ? url.host.substring(4) : url.host;
  final more =
      (url.path.isNotEmpty && url.path != '/') ||
      url.hasQuery ||
      url.hasFragment;
  return more ? '$host/…' : host;
}

/// How a link in rendered text looks and what its text carries: the
/// recognizer that opens it and the pointer's comings and goings.
@immutable
class LinkLook {
  const LinkLook({
    required this.recognizer,
    required this.style,
    required this.onEnter,
    required this.onExit,
  });

  final GestureRecognizer recognizer;
  final TextStyle style;
  final PointerEnterEventListener onEnter;
  final PointerExitEventListener onExit;
}

/// The web links in one piece of text, in the order they're built: in the
/// `link` color, underlined faintly, the underline full while the pointer
/// is on one, and the link dimmed while it's pressed. Each keeps its
/// recognizer and pointer callbacks across builds: hovering or pressing one
/// rebuilds the text, and a new recognizer would lose the tap, new
/// callbacks a new hover.
class Links {
  Links(this._rebuild);

  final void Function(VoidCallback change) _rebuild;
  var _disposed = false;

  /// The pointer can leave a link after its text is gone.
  void _setState(VoidCallback change) {
    if (!_disposed) _rebuild(change);
  }

  final _made = <_Link>[];
  var _next = 0;
  int? _hovered;
  Offset? _hoveredAt;
  int? _pressed;

  /// The address of the link the pointer's on, if any.
  String? get hoveredKey {
    final index = _hovered;
    return index == null || index >= _made.length ? null : _made[index].key;
  }

  /// Where the pointer came onto it, in global coordinates.
  Offset? get hoveredAt => _hovered == null ? null : _hoveredAt;

  /// Before a build.
  void start() => _next = 0;

  /// After a build: links it no longer has go.
  void finish() {
    while (_made.length > _next) {
      _made.removeLast().recognizer.dispose();
    }
  }

  void dispose() {
    _disposed = true;
    _next = 0;
    finish();
  }

  /// The next link in the text, to [key] (its address), opening with
  /// [open], in [color]; [hold], a long press on a touch screen, and
  /// [menu], a right click (its menu: [linkMenu]). Where touch comes first
  /// it has no underline ([underline] false).
  LinkLook next(
    String key,
    VoidCallback open,
    Color color, {
    bool underline = true,
    VoidCallback? hold,
    ValueChanged<Offset>? menu,
  }) {
    final index = _next++;
    if (index >= _made.length || _made[index].key != key) {
      final made = _Link(
        key,
        LinkRecognizer(),
        (event) {
          _setState(() {
            _hovered = index;
            _hoveredAt = event.position;
          });
        },
        (_) {
          if (_hovered == index) _setState(() => _hovered = null);
        },
      );
      if (index < _made.length) {
        _made[index].recognizer.dispose();
        _made[index] = made;
      } else {
        _made.add(made);
      }
    }
    final made = _made[index];
    made.recognizer
      ..onHold = hold
      ..onMenu = menu
      ..onTapDown = ((_) => _setState(() => _pressed = index))
      ..onTapCancel = (() => _setState(() => _pressed = null))
      ..onTap = () {
        _setState(() => _pressed = null);
        open();
      };
    final pressed = _pressed == index;
    final hovered = _hovered == index;
    final shown = pressed ? color.withValues(alpha: 0.7) : color;
    return LinkLook(
      recognizer: made.recognizer,
      style: TextStyle(
        color: shown,
        decoration: underline ? TextDecoration.underline : TextDecoration.none,
        decorationColor: hovered || pressed
            ? shown
            : color.withValues(alpha: 0.4),
      ),
      onEnter: made.onEnter,
      onExit: made.onExit,
    );
  }
}

/// The inline code in one piece of text, each copied by a single click or
/// tap on it, once it can't be the start of a double (which selects, as a
/// long press or a drag does). A tap while a selection is active only ends
/// it. Under the pointer, the code's fill goes a step brighter, with a tip
/// saying so; copied, it flashes that fill and "Copied" shows above it
/// ([copiedFor]). Each keeps its recognizer and callbacks across builds, as
/// [Links] does.
class _InlineCodes {
  _InlineCodes(this._state, this._rebuild);

  final State<Markdown> _state;
  final void Function(VoidCallback change) _rebuild;
  var _disposed = false;

  /// What shows over the text: the tip, then "Copied".
  final layer = OverlayPortalController();

  final _made = <_Code>[];
  var _next = 0;
  int? _hovered;
  Offset? _hoveredAt;

  /// The code copied last, while it flashes, and where it was tapped.
  int? _flashed;
  Offset? _copiedAt;

  /// How far above where it was tapped the code's line starts.
  var _lift = 0.0;
  Timer? _copied;

  /// A tap's copy, waiting to see whether a second tap makes it a double.
  Timer? _waiting;

  /// The latest press anywhere in the text: when, whether a selection was
  /// active then, and whether it was a double's second (a copy waited).
  DateTime? _downAt;
  var _downSelecting = false;
  var _downDouble = false;
  Offset? _tappedAt;

  void _setState(VoidCallback change) {
    if (!_disposed && _state.mounted) _rebuild(change);
  }

  void start() => _next = 0;

  void finish() {
    while (_made.length > _next) {
      _made.removeLast().recognizer.dispose();
    }
  }

  void dispose() {
    _disposed = true;
    _next = 0;
    finish();
    _copied?.cancel();
    _waiting?.cancel();
  }

  /// Whether words are selected in the selectable area around the text.
  bool _selecting() {
    if (!_state.mounted) return false;
    final region = _state.context
        .findAncestorStateOfType<SelectableRegionState>();
    return region != null &&
        region.contextMenuButtonItems.any(
          (item) => item.type == ContextMenuButtonType.copy,
        );
  }

  /// Every press in the text: one while a copy waits is a double's second,
  /// which selects instead.
  void down(PointerDownEvent event) {
    _downAt = DateTime.now();
    _downSelecting = _selecting();
    _downDouble = _waiting != null;
    _waiting?.cancel();
    _waiting = null;
  }

  void _tap(int index) {
    final at = _tappedAt;
    _tappedAt = null;
    final downAt = _downAt;
    // A tap with no press before it is a screen reader's: it copies.
    final pressed =
        downAt != null &&
        DateTime.now().difference(downAt) < const Duration(seconds: 5);
    _downAt = null;
    // A tap on words selected elsewhere ends the selection, as a tap on
    // plain text does; the code beneath copies with the next tap.
    if (pressed && _downSelecting) {
      _state.context
          .findAncestorStateOfType<SelectableRegionState>()
          ?.clearSelection();
      return;
    }
    if (pressed && _downDouble) return;
    final code = _made[index].code;
    final size = _made[index].fontSize;
    _waiting = Timer(pressed ? kDoubleTapTimeout : Duration.zero, () {
      _waiting = null;
      if (_disposed || !_state.mounted || _selecting()) return;
      unawaited(copyCode(_state.context, code));
      _copied?.cancel();
      _copied = Timer(copiedFor, () {
        _setState(() {
          _flashed = null;
          _copiedAt = null;
        });
        if (_hovered == null && layer.isShowing) layer.hide();
      });
      _setState(() {
        _flashed = index;
        _copiedAt = at;
        // Above the line, from the middle of it.
        _lift = MediaQuery.textScalerOf(_state.context).scale(size) * 0.7;
      });
      if (at != null && !layer.isShowing) layer.show();
    });
  }

  /// The next inline code in the text, [code], in [look].
  InlineSpan next(String code, TextStyle look) {
    final index = _next++;
    if (index >= _made.length ||
        _made[index].code != code ||
        _made[index].fontSize != (look.fontSize ?? 13)) {
      final made = _Code(code, look.fontSize ?? 13, TapGestureRecognizer());
      if (index < _made.length) {
        _made[index].recognizer.dispose();
        _made[index] = made;
      } else {
        _made.add(made);
      }
    }
    final made = _made[index];
    made.recognizer
      ..onTapUp = ((details) => _tappedAt = details.globalPosition)
      ..onTap = () => _tap(index);
    final lit = _hovered == index || _flashed == index;
    final fill = look.backgroundColor;
    return TextSpan(
      text: code,
      style: lit && fill != null
          ? look.copyWith(
              backgroundColor: Color.alphaBlend(
                Palette.of(_state.context).text.withValues(alpha: 0.1),
                fill,
              ),
            )
          : look,
      recognizer: made.recognizer,
      mouseCursor: SystemMouseCursors.click,
      onEnter: (event) {
        _setState(() {
          _hovered = index;
          _hoveredAt = event.position;
        });
        if (!layer.isShowing) layer.show();
      },
      onExit: (_) {
        if (_hovered != index) return;
        _setState(() => _hovered = null);
        if (_copiedAt == null && layer.isShowing) layer.hide();
      },
    );
  }

  /// "Copied" above where the code was tapped, else the tip for the code
  /// under the pointer, which only a pointer shows: "Click to copy".
  Widget buildLayer(BuildContext context) {
    final overlay = Overlay.maybeOf(context)?.context.findRenderObject();
    if (overlay is! RenderBox || !overlay.hasSize) {
      return const SizedBox.shrink();
    }
    final copiedAt = _copiedAt;
    if (copiedAt != null) {
      if (systemConfirmsCopy) return const SizedBox.shrink();
      return CustomSingleChildLayout(
        delegate: _AboveLayout(
          overlay.globalToLocal(copiedAt),
          _lift,
          _scrollBox(overlay) ?? Offset.zero & overlay.size,
        ),
        child: const CopiedCapsule(),
      );
    }
    final hovered = _hovered;
    final at = _hoveredAt;
    if (hovered == null || at == null) return const SizedBox.shrink();
    return _tipCard(
      context,
      overlay.globalToLocal(at),
      hovered,
      'Click to copy',
    );
  }

  /// Where the text's nearest up-and-down scrolling view is in [overlay]:
  /// a pane's transcript or page, so "Copied" never covers its header or
  /// the pane beside it.
  Rect? _scrollBox(RenderBox overlay) {
    if (!_state.mounted) return null;
    ScrollableState? found;
    _state.context.visitAncestorElements((element) {
      if (element is StatefulElement &&
          element.state is ScrollableState &&
          axisDirectionToAxis(
                (element.state as ScrollableState).axisDirection,
              ) ==
              Axis.vertical) {
        found = element.state as ScrollableState;
        return false;
      }
      return true;
    });
    final box = found?.context.findRenderObject();
    if (box is! RenderBox || !box.hasSize || !box.attached) return null;
    return MatrixUtils.transformRect(
      box.getTransformTo(overlay),
      Offset.zero & box.size,
    );
  }
}

class _Code {
  _Code(this.code, this.fontSize, this.recognizer);

  final String code;
  final double fontSize;
  final TapGestureRecognizer recognizer;
}

/// Just above [point], centred on it, kept inside [bounds]; just below
/// its line where there's no room above.
class _AboveLayout extends SingleChildLayoutDelegate {
  _AboveLayout(this.point, this.lift, this.bounds);

  final Offset point;

  /// How far above [point] it ends, besides a small gap.
  final double lift;

  final Rect bounds;

  @override
  BoxConstraints getConstraintsForChild(BoxConstraints constraints) =>
      constraints.loosen();

  @override
  Offset getPositionForChild(Size size, Size childSize) {
    const margin = Space.xs;
    final area = bounds.intersect(Offset.zero & size);
    final left = (point.dx - childSize.width / 2)
        .clamp(
          area.left + margin,
          math.max(area.left + margin, area.right - margin - childSize.width),
        )
        .toDouble();
    final above = point.dy - lift - Space.xs - childSize.height;
    final top = above >= area.top + margin ? above : point.dy + lift + Space.xs;
    return Offset(left, top);
  }

  @override
  bool shouldRelayout(_AboveLayout old) =>
      old.point != point || old.lift != lift || old.bounds != bounds;
}

/// A link's tap and, on a touch screen, its long press ([onHold]): the
/// two compete as a [GestureDetector]'s would, a quick tap opening the
/// link and a hold its menu. A right click ([onMenu]) is the link's own at
/// once, before the selection around it can take it for its Copy menu.
/// Still a tap recognizer, so a screen reader can open the link.
class LinkRecognizer extends TapGestureRecognizer {
  /// A long press by touch or a pencil; null where it does nothing.
  VoidCallback? onHold;

  /// A right click (or two-finger click), with where it was in global
  /// coordinates; null where it does nothing.
  set onMenu(ValueChanged<Offset>? menu) => onSecondaryTapUp = menu == null
      ? null
      : (details) => menu(details.globalPosition);

  final _hold = LongPressGestureRecognizer(
    supportedDevices: const {PointerDeviceKind.touch, PointerDeviceKind.stylus},
  );

  @override
  void addAllowedPointer(PointerDownEvent event) {
    final hold = onHold;
    if (hold != null) {
      _hold.onLongPress = hold;
      if (_hold.isPointerAllowed(event)) _hold.addPointer(event);
    }
    super.addAllowedPointer(event);
    if (event.buttons == kSecondaryButton) {
      resolve(GestureDisposition.accepted);
    }
  }

  @override
  void dispose() {
    _hold.dispose();
    super.dispose();
  }
}

/// A link's menu, held on a touch screen or right-clicked: titled with its
/// whole [address], so where it goes can be checked, offering Open and Copy
/// Link (Copy Path for a [file]), which copies the whole address. Right
/// clicked with a mouse ([at], in global coordinates), it's a menu at the
/// pointer: Open Link and Copy Link.
Future<void> linkMenu(
  BuildContext context, {
  required String address,
  required VoidCallback open,
  bool file = false,
  Offset? at,
}) async {
  final copyLabel = file ? 'Copy Path' : 'Copy Link';
  final copy = at != null && !touchFirst(context)
      ? await showPointerMenu<bool>(
          context,
          at: at,
          label: address,
          items: [
            PointerMenuItem(file ? 'Open' : 'Open Link', false),
            PointerMenuItem(copyLabel, true),
          ],
        )
      : await showActions<bool>(
          context,
          title: address,
          actions: [
            const SheetAction('Open', false),
            SheetAction(copyLabel, true),
          ],
        );
  if (copy == null || !context.mounted) return;
  if (copy) {
    await Clipboard.setData(ClipboardData(text: address));
  } else {
    open();
  }
}

/// The most characters an offered link's words can have as a button: more
/// reads as a paragraph, so it stays a link.
const offeredLinkMost = 40;

/// A link alone in its paragraph, the action an agent offers ("Open the
/// Hetzner console"): a filled button, never the primary, with ↗ for the
/// web or the file glyph, its whole [address] in its tooltip and in its
/// menu on a long press, since its words could say anything. On a phone
/// it's full width and as tall as the thumb row.
class OfferedLink extends StatelessWidget {
  const OfferedLink({
    super.key,
    required this.label,
    required this.address,
    required this.open,
    this.file = false,
  });

  final String label;
  final String address;
  final VoidCallback open;
  final bool file;

  @override
  Widget build(BuildContext context) {
    final button = HoverCard(
      card: (context) => Text(
        address,
        style: TypeScale.of(context).caption
            .copyWith(color: Palette.of(context).textMuted),
      ),
      child: GestureDetector(
        onLongPress: touchFirst(context)
            ? () => unawaited(
                linkMenu(context, address: address, open: open, file: file),
              )
            : null,
        child: RawGestureDetector(
          excludeFromSemantics: true,
          gestures: {
            LinkRecognizer:
                GestureRecognizerFactoryWithHandlers<LinkRecognizer>(
                  LinkRecognizer.new,
                  (recognizer) => recognizer.onMenu = (at) => unawaited(
                    linkMenu(
                      context,
                      address: address,
                      open: open,
                      file: file,
                      at: at,
                    ),
                  ),
                ),
          },
          child: Button(
            label: label,
            filled: true,
            semanticLabel: '$label, opens $address',
            glyph: (color) => ExtensionGlyph(
              icon: file ? 'file' : 'arrow-up-right',
              name: '',
              color: color,
              size: 14,
            ),
            onPressed: open,
          ),
        ),
      ),
    );
    if (!isPhoneLayout(context)) {
      return Align(alignment: AlignmentDirectional.centerStart, child: button);
    }
    return SizedBox(
      width: double.infinity,
      height: largeText(context) ? null : phoneThumbRow,
      child: button,
    );
  }
}

class _Link {
  _Link(this.key, this.recognizer, this.onEnter, this.onExit);

  final String key;
  final LinkRecognizer recognizer;
  final PointerEnterEventListener onEnter;
  final PointerExitEventListener onExit;
}

/// A fenced code block: Geist Mono on a panel, scrolling sideways rather
/// than wrapping, with a copy button in its corner ([CopyCorner]).
class CodeBlock extends StatelessWidget {
  const CodeBlock(
    this.code, {
    super.key,
    this.color,
    this.text,
    this.links = false,
    this.copy = true,
  });

  final String code;
  final Color? color;

  /// Whether it has its own copy button: not where a form beside it has
  /// a labelled Copy (a pairing command, a public key).
  final bool copy;

  /// Whether web addresses in [code] open when clicked, with [openLink]
  /// (a command's output, where a CLI prints the page to sign in on).
  final bool links;

  /// Shown instead of the plain [Text] of [code] (see
  /// [Markdown.textBlock]).
  final Widget? text;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final code = TypeScale.of(context).code;
    // On touch, a line's block is a finger's height, the button's target
    // all inside it.
    final touch = copy && touchFirst(context);
    // Its sideways scroll is its own: a phone's drawer doesn't take it.
    Widget block = NoDrawerGesture(
      child: SingleChildScrollView(
        scrollDirection: Axis.horizontal,
        padding: EdgeInsets.fromLTRB(
          Space.m,
          Space.s + 2,
          copy ? Space.s + copyGutter(context) : Space.m,
          Space.s + 2,
        ),
        // Selected where the pointer is at any zoom, scrolled or not.
        child: ScrolledSelection(
          child:
              text ??
              (links && webAddresses.hasMatch(this.code)
                  ? _LinkedCode(
                      this.code,
                      style: code.copyWith(color: color ?? palette.text),
                    )
                  : _plainCode(
                      context,
                      this.code,
                      code.copyWith(color: color ?? palette.text),
                    )),
        ),
      ),
    );
    if (touch) {
      block = ConstrainedBox(
        constraints: BoxConstraints(minHeight: Metrics.of(context).target),
        child: Align(
          alignment: Alignment.centerLeft,
          heightFactor: 1,
          child: block,
        ),
      );
    }
    if (copy) {
      block = CopyCorner(
        text: this.code,
        mask: true,
        oneLine: !this.code.contains('\n'),
        child: block,
      );
    }
    return Container(
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: palette.sidebar,
        borderRadius: BorderRadius.circular(Radii.panel),
        border: Border.all(color: palette.hairline),
      ),
      child: block,
    );
  }
}

/// [code] as a plain [Text], or with a find's matches marked (a tool
/// call's input and output) while there are any.
Widget _plainCode(BuildContext context, String code, TextStyle style) {
  final span = TextSpan(text: code, style: style);
  final marked = FindHighlight.mark(context, span);
  return identical(marked, span)
      ? Text(code, softWrap: false, style: style)
      : Text.rich(marked, softWrap: false);
}

/// http and https addresses in plain text, up to the first space, quote or
/// angle bracket; [_trimAddress] drops the punctuation after one.
@visibleForTesting
final webAddresses = RegExp(r'''https?://[^\s<>"'`]+''');

/// [match] without the punctuation that ends a sentence or closes a
/// bracket it didn't open: "(see https://a.com/x)." is https://a.com/x.
String _trimAddress(String match) {
  var end = match.length;
  while (end > 0) {
    final last = match[end - 1];
    if ('.,;:!?'.contains(last)) {
      end--;
    } else if (last == ')' || last == ']' || last == '}') {
      final open = {')': '(', ']': '[', '}': '{'}[last]!;
      final text = match.substring(0, end);
      if (open.allMatches(text).length >= last.allMatches(text).length) break;
      end--;
    } else {
      break;
    }
  }
  return match.substring(0, end);
}

/// [code] with its web addresses underlined and opening when clicked;
/// recognizers only for the addresses.
class _LinkedCode extends StatefulWidget {
  const _LinkedCode(this.code, {required this.style});

  final String code;
  final TextStyle style;

  @override
  State<_LinkedCode> createState() => _LinkedCodeState();
}

class _LinkedCodeState extends State<_LinkedCode> {
  late final _links = Links(setState);

  @override
  void dispose() {
    _links.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    _links.start();
    final palette = Palette.of(context);
    final code = widget.code;
    final spans = <InlineSpan>[];
    var at = 0;
    for (final match in webAddresses.allMatches(code)) {
      final address = _trimAddress(match[0]!);
      final url = Uri.tryParse(address);
      if (url == null || url.host.isEmpty) continue;
      if (match.start > at) {
        spans.add(TextSpan(text: code.substring(at, match.start)));
      }
      void open() => unawaited(openLink(context, url));
      final touch = touchFirst(context);
      final look = _links.next(
        address,
        open,
        palette.link,
        underline: !touch,
        hold: touch
            ? () => unawaited(linkMenu(context, address: address, open: open))
            : null,
        menu: (at) =>
            unawaited(linkMenu(context, address: address, open: open, at: at)),
      );
      spans.add(
        TextSpan(
          text: address,
          recognizer: look.recognizer,
          mouseCursor: SystemMouseCursors.click,
          onEnter: look.onEnter,
          onExit: look.onExit,
          style: look.style,
        ),
      );
      at = match.start + address.length;
    }
    if (at < code.length) spans.add(TextSpan(text: code.substring(at)));
    _links.finish();
    return Text.rich(
      // A find's matches marked, the addresses still opening.
      FindHighlight.mark(
        context,
        TextSpan(style: widget.style, children: spans),
      ),
      softWrap: false,
    );
  }
}

/// [Markdown.textBlock] with the count of blocks built so far, shared by
/// a quote's renderer so blocks are counted in reading order.
class _Blocks {
  _Blocks(this.build);

  final MarkdownTextBlock build;
  var _next = 0;

  Widget block(TextSpan span, Widget Function(TextSpan span) plain) =>
      build(_next++, span, plain);
}

Widget _plainRich(TextSpan span) => Text.rich(span);

/// The path a link's address means, as the agent wrote it: a path
/// ("/Users/…/a.md", "~/a.md", "guide.md") or a file:// address; null for
/// a web address or another scheme's, or an anchor.
String? _writtenPath(String href) {
  final url = Uri.tryParse(href);
  if (url == null || href.isEmpty || href.startsWith('#')) return null;
  if (url.scheme == 'file') {
    return url.path.isEmpty ? null : Uri.decodeFull(url.path);
  }
  if (url.hasScheme) return null;
  return Uri.decodeFull(href);
}

/// [span] and the spans in it opening [look]'s link when clicked, and
/// telling it when the pointer's on them.
InlineSpan _linked(InlineSpan span, LinkLook look) {
  if (span is! TextSpan) return span;
  return TextSpan(
    text: span.text,
    style: span.style,
    children: span.children == null
        ? null
        : [for (final child in span.children!) _linked(child, look)],
    recognizer: span.recognizer ?? look.recognizer,
    mouseCursor: SystemMouseCursors.click,
    onEnter: look.onEnter,
    onExit: look.onExit,
    semanticsLabel: span.semanticsLabel,
  );
}

/// Who "@word" can name, and what a tag for them does.
class _Mentions {
  _Mentions(this.agents, this.open, this.onFill);

  final Iterable<Agent> agents;
  final ValueChanged<String>? open;

  /// The text's color on a fill, for the tag's name ([MentionChip.onFill]).
  final Color? onFill;
}

/// A Markdown table in its place: its columns as wide as their words
/// while the whole table fits, each wrapped down towards its longest word
/// when it doesn't, so a side pane shows every column; a table wider than
/// that still scrolls sideways, under a scroll bar that shows there's
/// more.
class _WideTable extends StatefulWidget {
  const _WideTable({required this.table});

  final Table table;

  @override
  State<_WideTable> createState() => _WideTableState();
}

class _WideTableState extends State<_WideTable> {
  final _scroll = ScrollController();
  final _place = _TablePlace();
  var _wider = false;

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  bool _measured(ScrollMetricsNotification notification) {
    final wider = notification.metrics.maxScrollExtent > 0;
    if (wider != _wider) setState(() => _wider = wider);
    return false;
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return _PlaceWidth(
      place: _place,
      child: NotificationListener<ScrollMetricsNotification>(
        onNotification: _measured,
        child: RawScrollbar(
          controller: _scroll,
          thumbVisibility: true,
          // Under the table, never moved up into it by the screen's own
          // edges (an iPad's home indicator).
          padding: EdgeInsets.zero,
          thumbColor: palette.textFaint.withValues(alpha: 0.5),
          thickness: 6,
          radius: const Radius.circular(3),
          crossAxisMargin: 2,
          child: NoDrawerGesture(
            child: SingleChildScrollView(
              controller: _scroll,
              scrollDirection: Axis.horizontal,
              padding: EdgeInsets.only(bottom: _wider ? Space.s + 2 : 0),
              // Copied, a row's cells are tab-separated, rows on lines of
              // their own, as a spreadsheet takes them. Selected where the
              // pointer is at any zoom, scrolled sideways or not.
              child: ScrolledSelection(
                child: CopyShape(
                  cells: true,
                  child: _FitTable(place: _place, child: widget.table),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The width a [_WideTable] has, which its table, inside a scroll view
/// that lets it be any width, fits itself to.
class _TablePlace {
  double width = double.infinity;
  RenderBox? fit;
}

class _PlaceWidth extends SingleChildRenderObjectWidget {
  const _PlaceWidth({required this.place, super.child});

  final _TablePlace place;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderPlaceWidth(place);

  @override
  void updateRenderObject(BuildContext context, _RenderPlaceWidth render) {
    render.place = place;
  }
}

class _RenderPlaceWidth extends RenderProxyBox {
  _RenderPlaceWidth(this.place);

  _TablePlace place;

  @override
  void performLayout() {
    final width = constraints.maxWidth;
    if (width != place.width) {
      place.width = width;
      // Inside the scroll view the table's own constraints stay the same
      // whatever this width, so nothing else lays it out again.
      final fit = place.fit;
      if (fit != null) {
        invokeLayoutCallback<BoxConstraints>((_) => fit.markNeedsLayout());
      }
    }
    super.performLayout();
  }
}

class _FitTable extends SingleChildRenderObjectWidget {
  const _FitTable({required this.place, super.child});

  final _TablePlace place;

  @override
  RenderObject createRenderObject(BuildContext context) =>
      _RenderFitTable(place);

  @override
  void updateRenderObject(BuildContext context, _RenderFitTable render) {
    render.place = place;
  }
}

class _RenderFitTable extends RenderProxyBox {
  _RenderFitTable(this._place);

  _TablePlace _place;
  set place(_TablePlace value) {
    if (identical(value, _place)) return;
    if (identical(_place.fit, this)) _place.fit = null;
    _place = value;
    if (attached) _place.fit = this;
    markNeedsLayout();
  }

  @override
  void attach(PipelineOwner owner) {
    super.attach(owner);
    _place.fit = this;
  }

  @override
  void detach() {
    if (identical(_place.fit, this)) _place.fit = null;
    super.detach();
  }

  /// As wide as the place, or as the table's longest words side by side
  /// when that's wider.
  BoxConstraints _fitted(BoxConstraints constraints, RenderBox child) {
    final most = math.min(
      constraints.maxWidth,
      math.max(_place.width, child.getMinIntrinsicWidth(double.infinity)),
    );
    return BoxConstraints(
      minWidth: math.min(constraints.minWidth, most),
      maxWidth: most,
      minHeight: constraints.minHeight,
      maxHeight: constraints.maxHeight,
    );
  }

  @override
  Size computeDryLayout(BoxConstraints constraints) {
    final child = this.child;
    if (child == null) return constraints.smallest;
    return constraints.constrain(
      child.getDryLayout(_fitted(constraints, child)),
    );
  }

  @override
  void performLayout() {
    final child = this.child;
    if (child == null) {
      size = constraints.smallest;
      return;
    }
    child.layout(_fitted(constraints, child), parentUsesSize: true);
    size = constraints.constrain(child.size);
  }
}

class _Renderer {
  _Renderer(
    this.palette,
    this.color,
    this.type, [
    this.textBlocks,
    this.link,
    this.shortened,
    this.mentions,
    this.mark,
    this.files,
    this.fileLink,
    this.code,
    this.pathLink,
    this.offer,
  ]);

  /// A link alone in its paragraph as a button ([OfferedLink]), from its
  /// address and words; null where links stay links, or for one that does.
  final Widget? Function(String href, String text)? offer;

  /// How a path the agent wrote looks and opens when it names a file
  /// ([FilesOf]): inline code, a link's address, or an absolute or home
  /// path in the text. Null where paths are only words.
  final LinkLook? Function(String written)? pathLink;

  /// Inline code as a span copied by a click or tap on it
  /// ([_InlineCodes.next]); null where it's only shown.
  final InlineSpan Function(String code, TextStyle style)? code;

  /// Pictures and videos shown in place ([Markdown.files]); null where
  /// a picture is its words.
  final MarkdownFiles? files;

  /// How a link to a file here looks and opens; null where none open.
  final LinkLook? Function(String src)? fileLink;

  /// A find's matches marked in a span ([FindHighlight]); null where
  /// nothing's found.
  final TextSpan Function(TextSpan span)? mark;

  TextSpan _marked(TextSpan span) => mark?.call(span) ?? span;

  final Palette palette;
  final Color color;

  /// Its type: 17pt reading text on a phone, the Mac's 13pt elsewhere.
  final TypeScale type;

  /// How a link to `href` looks and opens; null where links don't open.
  final LinkLook? Function(String href)? link;

  /// Null when the text is plain [Text]s (the transcript).
  final _Blocks? textBlocks;

  /// Where a long bare address shows short ([Markdown.shortLinks]), the
  /// addresses shown so; null where they show whole.
  final Set<String>? shortened;

  /// Who an @mention can name; null where none can.
  final _Mentions? mentions;

  TextStyle get _body => type.body.copyWith(color: color);

  List<Widget> blocks(List<md.Node> nodes) {
    final widgets = <Widget>[];
    for (final node in nodes) {
      final widget = _block(node);
      if (widget == null) continue;
      if (widgets.isNotEmpty) widgets.add(const SizedBox(height: Space.m));
      widgets.add(widget);
    }
    return widgets;
  }

  Widget? _block(md.Node node) {
    if (node is md.Text) {
      final text = node.text.trim();
      if (text.isEmpty) return null;
      final blocks = textBlocks;
      return blocks == null
          ? Text.rich(_marked(TextSpan(text: text, style: _body)))
          : blocks.block(TextSpan(text: text, style: _body), _plainRich);
    }
    if (node is! md.Element) return null;
    switch (node.tag) {
      case 'p':
        return _offered(node) ?? _withMedia(node.children, _body);
      case 'h1':
      case 'h2':
        return _rich(
          node.children,
          type.emphasis.copyWith(
            color: color,
            // A step and two over the text: 18 and 16 over the Mac's 13,
            // 22 and 20 over a phone's 17.
            fontSize: type.body.fontSize! + (node.tag == 'h1' ? 5 : 3),
          ),
        );
      case 'h3':
      case 'h4':
      case 'h5':
      case 'h6':
        return _rich(
          node.children,
          type.label.copyWith(color: color, fontWeight: FontWeight.w600),
        );
      case 'pre':
        final code = _trimTrailingNewline(node.textContent);
        final blocks = textBlocks;
        final span = TextSpan(
          text: code,
          style: type.code.copyWith(color: palette.text),
        );
        final marked = _marked(span);
        return CodeBlock(
          code,
          // Found in, it shows its matches (and its addresses don't open
          // meanwhile).
          text: blocks == null && marked != span
              ? Text.rich(marked, softWrap: false)
              : blocks?.block(span, (span) => Text.rich(span, softWrap: false)),
        );
      case 'ul':
      case 'ol':
        return _list(node);
      case 'blockquote':
        return Container(
          padding: const EdgeInsets.only(left: Space.m),
          decoration: BoxDecoration(
            border: Border(left: BorderSide(color: palette.hairline, width: 2)),
          ),
          child: CopyShape(
            separator: '\n\n',
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: _Renderer(
                palette,
                palette.textMuted,
                type,
                textBlocks,
                link,
                shortened,
                mentions,
                mark,
                files,
                fileLink,
                code,
                pathLink,
                offer,
              ).blocks(node.children ?? const []),
            ),
          ),
        );
      case 'hr':
        return Container(height: 1, color: palette.hairline);
      case 'table':
        return _table(node);
      default:
        return _rich(node.children, _body);
    }
  }

  Widget _list(md.Element list) {
    final ordered = list.tag == 'ol';
    var number = int.tryParse(list.attributes['start'] ?? '') ?? 1;
    final items = <Widget>[];
    for (final item in list.children ?? const <md.Node>[]) {
      if (item is! md.Element || item.tag != 'li') continue;
      final marker = ordered ? '${number++}.' : '•';
      if (items.isNotEmpty) items.add(const SizedBox(height: Space.xs));
      items.add(
        // Copied with more than itself, an item keeps its marker, its
        // other lines under its text; the marker isn't selected on its own.
        CopyShape(
          lead: '$marker ',
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(
                width: ordered ? 22 : 14,
                child: Unselectable(
                  child: Text(
                    marker,
                    style: _body.copyWith(color: palette.textMuted),
                  ),
                ),
              ),
              Expanded(child: _listItem(item)),
            ],
          ),
        ),
      );
    }
    return CopyShape(
      separator: '\n',
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: items,
      ),
    );
  }

  /// List items hold either inline content (tight lists) or blocks (loose
  /// lists and nested lists).
  Widget _listItem(md.Element item) {
    final children = item.children ?? const <md.Node>[];
    final inline = <md.Node>[];
    final parts = <Widget>[];
    void flushInline() {
      if (inline.isEmpty) return;
      parts.add(_withMedia(List.of(inline), _body));
      inline.clear();
    }

    for (final child in children) {
      if (child is md.Element && _isBlock(child.tag)) {
        flushInline();
        final block = _block(child);
        if (block == null) continue;
        if (parts.isNotEmpty) parts.add(const SizedBox(height: Space.xs));
        parts.add(block);
      } else {
        inline.add(child);
      }
    }
    flushInline();
    return CopyShape(
      separator: '\n',
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: parts,
      ),
    );
  }

  Widget _table(md.Element table) {
    final rows = <TableRow>[];
    void addRows(md.Element section, {required bool header}) {
      for (final row in section.children ?? const <md.Node>[]) {
        if (row is! md.Element || row.tag != 'tr') continue;
        final cells = <Widget>[];
        for (final cell in row.children ?? const <md.Node>[]) {
          if (cell is! md.Element) continue;
          cells.add(
            Padding(
              padding: const EdgeInsets.symmetric(
                horizontal: Space.s,
                vertical: Space.xs + 2,
              ),
              child: _rich(
                cell.children,
                header ? type.label.copyWith(color: color) : _body,
              ),
            ),
          );
        }
        if (rows.isNotEmpty && cells.length != rows.first.children.length) {
          continue;
        }
        rows.add(
          TableRow(
            decoration: BoxDecoration(
              border: Border(bottom: BorderSide(color: palette.hairline)),
            ),
            children: cells,
          ),
        );
      }
    }

    for (final section in table.children ?? const <md.Node>[]) {
      if (section is! md.Element) continue;
      addRows(section, header: section.tag == 'thead');
    }
    if (rows.isEmpty) return const SizedBox.shrink();
    return _WideTable(
      table: Table(
        defaultColumnWidth: const IntrinsicColumnWidth(),
        children: rows,
      ),
    );
  }

  /// [nodes] as [_rich] shows them, except that each picture or video
  /// [files] shows in place is a block of its own, between the words
  /// before and after it; it's no part of the text, so comments and finds
  /// count the words alone.
  Widget _withMedia(List<md.Node>? nodes, TextStyle style) {
    final files = this.files;
    final all = nodes ?? const <md.Node>[];
    if (files == null ||
        !all.any((node) => node is md.Element && node.tag == 'img')) {
      return _rich(all, style);
    }
    final parts = <Widget>[];
    final words = <md.Node>[];
    void flush() {
      final blank = words.every(
        (node) =>
            (node is md.Text && node.text.trim().isEmpty) ||
            (node is md.Element && node.tag == 'br'),
      );
      if (!blank) {
        // The space beside a picture taken out is no part of the words.
        final first = words.first;
        if (first is md.Text) words.first = md.Text(first.text.trimLeft());
        final last = words.last;
        if (last is md.Text) words.last = md.Text(last.text.trimRight());
        parts.add(_rich(List.of(words), style));
      }
      words.clear();
    }

    for (final node in all) {
      final embed = node is md.Element && node.tag == 'img'
          ? files.embed(
              node.attributes['src'] ?? '',
              node.attributes['alt'] ?? '',
            )
          : null;
      if (embed == null) {
        words.add(node);
        continue;
      }
      flush();
      parts.add(embed);
    }
    flush();
    if (parts.length == 1) return parts.single;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final (index, part) in parts.indexed) ...[
          if (index > 0) const SizedBox(height: Space.s),
          part,
        ],
      ],
    );
  }

  Widget _rich(List<md.Node>? nodes, TextStyle style) {
    final spans = <InlineSpan>[];
    _inline(nodes ?? const [], style, spans);
    final span = TextSpan(style: style, children: spans);
    final blocks = textBlocks;
    return blocks == null
        ? Text.rich(_marked(span))
        : blocks.block(span, _plainRich);
  }

  /// [inLink]: inside a link that opens, where a click on code opens it.
  void _inline(
    List<md.Node> nodes,
    TextStyle style,
    List<InlineSpan> out, {
    bool inLink = false,
  }) {
    for (final node in nodes) {
      if (node is md.Text) {
        if (inLink || pathLink == null) {
          out.add(TextSpan(text: node.text));
        } else {
          _withPaths(node.text, out);
        }
        continue;
      }
      if (node is! md.Element) continue;
      final children = node.children ?? const <md.Node>[];
      final TextStyle? inner = switch (node.tag) {
        'strong' => const TextStyle(fontWeight: FontWeight.w600),
        'em' => const TextStyle(fontStyle: FontStyle.italic),
        'del' => const TextStyle(decoration: TextDecoration.lineThrough),
        'a' => TextStyle(
          decoration: TextDecoration.underline,
          decorationColor: palette.textFaint,
        ),
        _ => null,
      };
      switch (node.tag) {
        case 'code':
          final look = TextStyle(
            fontFamily: TextStyles.mono,
            fontSize: (style.fontSize ?? 13) - 1,
            backgroundColor: palette.selected,
          );
          final file = inLink || !pathLike(node.textContent)
              ? null
              : pathLink?.call(node.textContent);
          if (file != null) {
            if (_fileGlyph(file, style) case final glyph?) out.add(glyph);
            out.add(
              _linked(
                TextSpan(text: node.textContent, style: look.merge(file.style)),
                file,
              ),
            );
            continue;
          }
          final copied = inLink ? null : code;
          out.add(
            copied == null
                ? TextSpan(text: node.textContent, style: look)
                : copied(node.textContent, look),
          );
        case mentionTag:
          final word = node.textContent;
          final mentions = this.mentions;
          final agent = mentions == null
              ? null
              : resolveMention(word, mentions.agents);
          out.add(
            agent == null
                ? TextSpan(text: '@$word')
                : WidgetSpan(
                    alignment: PlaceholderAlignment.middle,
                    child: MentionChip(
                      agent: agent,
                      style: style,
                      onFill: mentions!.onFill,
                      open: mentions.open,
                    ),
                  ),
          );
        case 'br':
          out.add(const TextSpan(text: '\n'));
        case 'img':
          out.add(_picture(node));
        case 'input':
          final checked = node.attributes['checked'] != null;
          out.add(TextSpan(text: checked ? '☑ ' : '☐ '));
        case 'a':
          final href = node.attributes['href'] ?? '';
          final web = link?.call(href);
          final look = web ?? _fileHref(href);
          if (web == null && look != null) {
            if (_fileGlyph(look, style) case final glyph?) out.add(glyph);
          }
          var nested = <InlineSpan>[];
          _inline(children, style, nested, inLink: look != null);
          final short = look == null || shortened == null
              ? null
              : shortAddress(node.textContent, href);
          if (short != null) {
            nested = [TextSpan(text: short)];
            shortened!.add(href);
          }
          out.add(
            TextSpan(
              style: look?.style ?? inner,
              // A click lands on the text's own span, so each piece of the
              // link's text carries the recognizer.
              children: look == null
                  ? nested
                  : [for (final span in nested) _linked(span, look)],
              recognizer: look?.recognizer,
              mouseCursor: look == null
                  ? MouseCursor.defer
                  : SystemMouseCursors.click,
              onEnter: look?.onEnter,
              onExit: look?.onExit,
            ),
          );
        default:
          final nested = <InlineSpan>[];
          _inline(children, style, nested, inLink: inLink);
          out.add(TextSpan(style: inner, children: nested));
      }
    }
  }

  /// A link to a file the agent means: a path ("/Users/…/a.md",
  /// "~/a.md", "guide.md") or a file:// address, as [pathLink] has it.
  LinkLook? _fileHref(String href) {
    final written = _writtenPath(href);
    return written == null ? null : pathLink?.call(written);
  }

  /// The file glyph before a file link's words, in its color. Not in a
  /// file's text, whose comments are placed on its words alone.
  InlineSpan? _fileGlyph(LinkLook look, TextStyle style) {
    if (textBlocks != null) return null;
    final size = style.fontSize ?? type.body.fontSize ?? 13;
    return WidgetSpan(
      alignment: PlaceholderAlignment.middle,
      child: Padding(
        padding: const EdgeInsetsDirectional.only(end: 2),
        child: ExcludeSemantics(
          child: ExtensionGlyph(
            icon: 'file',
            name: '',
            color: look.style.color ?? palette.link,
            size: size,
          ),
        ),
      ),
    );
  }

  /// A paragraph that's a link alone (or an absolute or home path alone):
  /// the button [offer] makes of it, if any.
  Widget? _offered(md.Element paragraph) {
    final offer = this.offer;
    if (offer == null) return null;
    final parts = [
      for (final node in paragraph.children ?? const <md.Node>[])
        if (node is! md.Text || node.text.trim().isNotEmpty) node,
    ];
    if (parts.length != 1) return null;
    final only = parts.single;
    if (only is md.Element && only.tag == 'a') {
      return offer(only.attributes['href'] ?? '', only.textContent.trim());
    }
    if (only is md.Text && pathLink != null) {
      final text = only.text.trim();
      final paths = pathsIn(text).toList();
      if (paths.length == 1 && paths.single.path == text) {
        return offer(text, text);
      }
    }
    return null;
  }

  /// [text], with each absolute or home path in it that names a file a
  /// link that opens it.
  void _withPaths(String text, List<InlineSpan> out) {
    var from = 0;
    for (final (:start, :path) in pathsIn(text)) {
      final look = pathLink!(path);
      if (look == null) continue;
      if (start > from) out.add(TextSpan(text: text.substring(from, start)));
      if (_fileGlyph(look, type.body) case final glyph?) out.add(glyph);
      out.add(_linked(TextSpan(text: path, style: look.style), look));
      from = start + path.length;
    }
    if (from < text.length) out.add(TextSpan(text: text.substring(from)));
  }

  /// A picture not shown in place, as words: on the web, a link to it,
  /// never fetched; a file here that opens (a document, an
  /// SVG), a link that opens it; else its words alone.
  InlineSpan _picture(md.Element node) {
    final src = node.attributes['src'] ?? '';
    final alt = node.attributes['alt'] ?? '';
    final look = link?.call(src) ?? fileLink?.call(src);
    if (look == null) return TextSpan(text: alt);
    final words = alt.trim().isNotEmpty
        ? alt
        : src.split('/').where((part) => part.isNotEmpty).lastOrNull ?? src;
    return _linked(TextSpan(text: words, style: look.style), look);
  }

  static bool _isBlock(String tag) => const {
    'p',
    'ul',
    'ol',
    'pre',
    'blockquote',
    'h1',
    'h2',
    'h3',
    'h4',
    'h5',
    'h6',
    'hr',
    'table',
  }.contains(tag);
}

/// An HTML block, read and left out: an empty text, which the renderer
/// skips.
class _HiddenHtmlBlock extends md.HtmlBlockSyntax {
  const _HiddenHtmlBlock();

  @override
  md.Node parse(md.BlockParser parser) {
    parseChildLines(parser);
    return md.Text('');
  }
}

/// An inline HTML tag or comment, left out; the words between an opening
/// and closing tag stay.
class _HiddenInlineHtml extends md.InlineHtmlSyntax {
  @override
  bool onMatch(md.InlineParser parser, Match match) => true;
}

String _trimTrailingNewline(String text) =>
    text.endsWith('\n') ? text.substring(0, text.length - 1) : text;

/// [text] (an agent's Markdown) as it reads, for copying a whole message
/// where nothing is selected (a phone's touch-and-hold Copy): the same
/// shape a selection of the rendered text copies ([CopyShape]). Paragraphs
/// and other blocks are a blank line apart; a list item is a line with its
/// "• " or "1. ", its other lines and nested lists indented under its text;
/// a table's cells are tab-separated, a row a line; code is as written;
/// emphasis and link markers are gone, leaving their words. With [agents],
/// an @mention of one of them is its name, as its tag copies.
String markdownToPlain(String text, {Iterable<Agent> agents = const []}) {
  final nodes = md.Document(
    extensionSet: md.ExtensionSet.gitHubFlavored,
    encodeHtml: false,
    inlineSyntaxes: [if (agents.isNotEmpty) MentionSyntax()],
  ).parse(text);
  return _Plain(agents).blocks(nodes);
}

class _Plain {
  _Plain(this.agents);

  final Iterable<Agent> agents;

  String blocks(List<md.Node> nodes, [String separator = '\n\n']) =>
      [for (final node in nodes) ?_block(node)]
          .where((part) => part.isNotEmpty)
          .join(separator);

  String? _block(md.Node node) {
    if (node is md.Text) return node.text.trim();
    if (node is! md.Element) return null;
    return switch (node.tag) {
      'pre' => _trimTrailingNewline(node.textContent),
      'ul' || 'ol' => _list(node),
      'blockquote' => blocks(node.children ?? const []),
      'hr' => null,
      'table' => _table(node),
      _ => inline(node.children ?? const []),
    };
  }

  String _list(md.Element list) {
    final ordered = list.tag == 'ol';
    var number = int.tryParse(list.attributes['start'] ?? '') ?? 1;
    final items = <String>[];
    for (final item in list.children ?? const <md.Node>[]) {
      if (item is! md.Element || item.tag != 'li') continue;
      final lead = ordered ? '${number++}. ' : '• ';
      final lines = _item(item).split('\n');
      final pad = ' ' * lead.length;
      items.add(
        [
          '$lead${lines.first}',
          for (final line in lines.skip(1)) line.isEmpty ? '' : '$pad$line',
        ].join('\n'),
      );
    }
    return items.join('\n');
  }

  /// A list item's parts, a line apart: its words, then any blocks in it.
  String _item(md.Element item) {
    final parts = <String>[];
    final words = <md.Node>[];
    void flush() {
      if (words.isEmpty) return;
      parts.add(inline(List.of(words)));
      words.clear();
    }

    for (final child in item.children ?? const <md.Node>[]) {
      if (child is md.Element && _Renderer._isBlock(child.tag)) {
        flush();
        final block = _block(child);
        if (block != null && block.isNotEmpty) parts.add(block);
      } else {
        words.add(child);
      }
    }
    flush();
    return parts.where((part) => part.isNotEmpty).join('\n');
  }

  String _table(md.Element table) {
    final rows = <List<String>>[];
    for (final section in table.children ?? const <md.Node>[]) {
      if (section is! md.Element) continue;
      for (final row in section.children ?? const <md.Node>[]) {
        if (row is! md.Element || row.tag != 'tr') continue;
        final cells = [
          for (final cell in row.children ?? const <md.Node>[])
            if (cell is md.Element) inline(cell.children ?? const []),
        ];
        // As the table shows it: rows that don't fit its columns are left out.
        if (rows.isNotEmpty && cells.length != rows.first.length) continue;
        rows.add(cells);
      }
    }
    return [for (final row in rows) row.join('\t')].join('\n');
  }

  String inline(List<md.Node> nodes) {
    final out = StringBuffer();
    void walk(List<md.Node> nodes) {
      for (final node in nodes) {
        if (node is md.Text) {
          out.write(node.text);
          continue;
        }
        if (node is! md.Element) continue;
        switch (node.tag) {
          case 'code':
            out.write(node.textContent);
          case 'br':
            out.write('\n');
          case 'img':
            out.write(node.attributes['alt'] ?? '');
          case 'input':
            out.write(node.attributes['checked'] != null ? '☑ ' : '☐ ');
          case mentionTag:
            final word = node.textContent;
            out.write(resolveMention(word, agents)?.name ?? '@$word');
          default:
            walk(node.children ?? const []);
        }
      }
    }

    walk(nodes);
    return out.toString();
  }
}
