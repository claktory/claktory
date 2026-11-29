// The file a review request asks about, wherever the request shows: on the
// opened card a tile that's one button (its glyph or a picture's
// thumbnail, its name, its folder in short, "This changed since you last
// looked." when it did, and Review ›), and on a closed review row its own
// Review button, so one tap opens the file without opening the card first.

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'ask_card.dart' show openReview;
import 'backend.dart';
import 'controls.dart';
import 'copy_button.dart' show copyCode;
import 'files_on.dart';
import 'identity.dart';
import 'inbox.dart' show NeedsYouItem;
import 'layout.dart' show viewerKindFor;
import 'mobile/drawer.dart' show largeText;
import 'mobile/metrics.dart';
import 'mobile/presentation.dart' show showActions;
import 'paced.dart' show FilePreviews;
import 'pinned_agents.dart'
    show PointerMenuItem, showPointerMenu, sheetActionsOf;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'share_files.dart' show canShareFiles, shareFiles;
import 'viewers/file_cache.dart'
    show FileCache, originalVariant, previewVariant;

/// The words under a reworked file's name, as the review page's line says.
const reviewChangedWords = 'This changed since you last looked.';

/// Whether a closed Needs you row for [entry] gets its own Review: a review
/// request still waiting, its agent's.
bool showsReviewButton(Entry? entry) {
  if (entry == null || !entry.hasAskPerson()) return false;
  final ask = entry.askPerson;
  return ask.reviewPath.isNotEmpty &&
      !ask.withdrawn &&
      (ask.state == AskPersonState.ASK_PERSON_STATE_PENDING ||
          ask.state == AskPersonState.ASK_PERSON_STATE_UNSPECIFIED);
}

/// Opens the file [entry] asks to have reviewed, for [item]: as the card's
/// Review does (over focus mode's stage, a phone's page, or beside the
/// conversation), the talk so far remembered as seen.
void openReviewOf(BuildContext context, NeedsYouItem item, Entry entry) {
  final ask = entry.askPerson;
  openReview(
    context,
    item.agentId,
    ask.reviewPath,
    card: (seq: item.seq, talkSeen: ask.thread.length),
  );
}

/// What kind of file [path] is, for its glyph: by the viewer that shows it.
String reviewGlyphFor(String path) => switch (viewerKindFor(path)) {
  'image' => 'image',
  'video' => 'film',
  'pdf' => 'book-open',
  _ => 'file',
};

/// [path]'s folder in short: the project it's in by name, then the folders
/// under it ("Bakery › site"); outside every project, from the home folder
/// ("~/notes"). Never a full /Users/… path; empty for a file at the root.
String reviewFolder(Workspace workspace, String path) {
  final slash = path.lastIndexOf('/');
  if (slash <= 0) return '';
  final folder = path.substring(0, slash);
  Project? within;
  for (final project in workspace.projects) {
    final root = project.path;
    if (root.isEmpty) continue;
    if (folder != root && !folder.startsWith('$root/')) continue;
    if (within == null || root.length > within.path.length) within = project;
  }
  if (within != null) {
    final rest = folder
        .substring(within.path.length)
        .split('/')
        .where((part) => part.isNotEmpty);
    return [within.name, ...rest].join(' › ');
  }
  return folder.replaceFirst(RegExp(r'^/(Users|home)/[^/]+(?=/|$)'), '~');
}

/// A review request's file as one button: its glyph (a picture's thumbnail
/// once it's here), its name, its folder in short, the changed line when
/// the file changed since the person last answered on it, and Review ›.
/// The full path in a pointer's tooltip; a long press or a right click
/// offers Review, Copy path and Share.
class ReviewFileTile extends StatelessWidget {
  const ReviewFileTile({
    super.key,
    required this.path,
    required this.onReview,
    this.changed = false,
  });

  final String path;

  /// Null once there's nothing to review (its agent took it back): the
  /// file alone, not a button.
  final VoidCallback? onReview;

  /// The file changed since the person last answered on it.
  final bool changed;

  /// How tall it is on a phone: a thumb's tap.
  static const phoneHeight = 64.0;

  /// Its actions: at the pointer [at] (a right click), else as a sheet
  /// (a long press).
  Future<void> _menu(BuildContext context, {Offset? at}) async {
    final onReview = this.onReview;
    final items = [
      if (onReview != null) const PointerMenuItem('Review', 'review'),
      const PointerMenuItem('Copy path', 'copy'),
      if (canShareFiles) const PointerMenuItem('Share…', 'share'),
    ];
    final chosen = at != null
        ? await showPointerMenu<String>(
            context,
            at: at,
            items: items,
            label: path,
          )
        : await showActions<String>(
            context,
            title: path,
            actions: sheetActionsOf(items),
          );
    if (!context.mounted) return;
    switch (chosen) {
      case 'review':
        onReview?.call();
      case 'copy':
        await copyCode(context, path);
      case 'share':
        final box = context.findRenderObject();
        await shareFiles(
          context,
          [path],
          from: box is RenderBox && box.hasSize
              ? box.localToGlobal(Offset.zero) & box.size
              : null,
        );
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final phone = isPhoneLayout(context);
    final workspace = AppScope.of(context).workspace.workspace;
    final slash = path.lastIndexOf('/');
    final name = slash < 0 ? path : path.substring(slash + 1);
    final folder = reviewFolder(workspace, path);
    final onReview = this.onReview;
    final thumb = phone ? 40.0 : 32.0;
    final large = largeText(context);
    final texts = [
      // On a phone cut in its middle, so its extension shows.
      phone
          ? MiddleCutText(
              name,
              maxLines: large ? 2 : 1,
              style: type.label.copyWith(color: palette.text),
            )
          : Text(
              name,
              maxLines: large ? 2 : 1,
              overflow: TextOverflow.ellipsis,
              style: type.label.copyWith(color: palette.text),
            ),
      if (folder.isNotEmpty)
        Text(
          folder,
          maxLines: large ? 3 : 1,
          overflow: TextOverflow.ellipsis,
          style: type.caption.copyWith(color: palette.textMuted),
        ),
      // Marked by a signal dot, its words in text: signal is too light for
      // caption-sized words.
      if (changed)
        Text.rich(
          TextSpan(
            children: [
              WidgetSpan(
                alignment: PlaceholderAlignment.middle,
                child: Padding(
                  padding: const EdgeInsets.only(right: Space.xs + 2),
                  child: Dot(color: palette.signal),
                ),
              ),
              const TextSpan(text: reviewChangedWords),
            ],
          ),
          style: type.caption.copyWith(color: palette.text),
        ),
    ];
    // Worded and grown as the buttons beside it are (to 2× on a phone), its
    // chevron growing with it.
    final review = MediaQuery.withClampedTextScaling(
      maxScaleFactor: phone ? 2 : double.infinity,
      child: Builder(
        builder: (context) => Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text('Review', style: type.label.copyWith(color: palette.text)),
            ExtensionGlyph(
              icon: 'chevron-right',
              name: '',
              color: palette.textMuted,
              size: (phone ? 20 : 16) * glyphGrowth(context),
            ),
          ],
        ),
      ),
    );
    final thumbnail = _FileThumb(path: path, size: thumb);
    Widget tile(bool hovered) => Container(
      constraints: BoxConstraints(minHeight: phone ? phoneHeight : 0),
      padding: const EdgeInsets.fromLTRB(Space.s, Space.s, Space.m, Space.s),
      decoration: BoxDecoration(
        // Lifted from the card as a filled button is, darker under a
        // pointer or a finger.
        color: onReview == null
            ? palette.canvas
            : hovered
            ? palette.selected
            : palette.hover,
        border: Border.all(color: palette.hairline),
        borderRadius: BorderRadius.circular(Radii.control),
      ),
      // At the largest text sizes, one thing under another, so the name and
      // the changed line keep the tile's width.
      child: large
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                thumbnail,
                const SizedBox(height: Space.xs),
                ...texts,
                if (onReview != null) ...[
                  const SizedBox(height: Space.xs),
                  Align(alignment: Alignment.centerRight, child: review),
                ],
              ],
            )
          : Row(
              children: [
                thumbnail,
                const SizedBox(width: Space.s + 2),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    mainAxisSize: MainAxisSize.min,
                    children: texts,
                  ),
                ),
                if (onReview != null) ...[
                  const SizedBox(width: Space.s),
                  review,
                ],
              ],
            ),
    );
    final label = [
      if (onReview != null) 'Review $name' else name,
      if (folder.isNotEmpty) 'in $folder',
    ].join(', ');
    final button = Semantics(
      button: onReview != null,
      label: changed ? '$label. $reviewChangedWords' : label,
      excludeSemantics: true,
      onTap: onReview,
      onLongPress: () => unawaited(_menu(context)),
      child: GestureDetector(
        onLongPress: () => unawaited(_menu(context)),
        onSecondaryTapUp: (details) =>
            unawaited(_menu(context, at: details.globalPosition)),
        child: Pressable(
          onTap: onReview,
          builder: (context, hovered) => tile(hovered),
        ),
      ),
    );
    // The full path, under a pointer (an iPad's too).
    if (phone) return button;
    return HoverCard(card: (context) => Text(path), child: button);
  }
}

/// [text] in at most [maxLines], cut in its middle as much as it must to
/// fit, so both its ends show ("quarterly-field…shoreline.md"): a file's
/// name keeps its extension. Read whole by VoiceOver.
class MiddleCutText extends StatelessWidget {
  const MiddleCutText(
    this.text, {
    super.key,
    required this.style,
    this.maxLines = 1,
  });

  final String text;
  final TextStyle style;
  final int maxLines;

  @override
  Widget build(BuildContext context) => LayoutBuilder(
    builder: (context, box) {
      final scaler = MediaQuery.textScalerOf(context);
      final direction = Directionality.of(context);
      bool fits(String shown) {
        final painter = TextPainter(
          text: TextSpan(text: shown, style: style),
          textDirection: direction,
          textScaler: scaler,
          maxLines: maxLines,
        )..layout(maxWidth: box.maxWidth);
        final over = painter.didExceedMaxLines;
        painter.dispose();
        return !over;
      }

      var shown = text;
      if (box.maxWidth.isFinite && !fits(text)) {
        // The longest cut that fits.
        var low = 1, high = text.characters.length - 1;
        shown = middleCut(text, low);
        while (low <= high) {
          final mid = (low + high) ~/ 2;
          final cut = middleCut(text, mid);
          if (fits(cut)) {
            shown = cut;
            low = mid + 1;
          } else {
            high = mid - 1;
          }
        }
      }
      return Text(
        shown,
        semanticsLabel: text,
        maxLines: maxLines,
        overflow: TextOverflow.clip,
        style: style,
      );
    },
  );
}

/// [text] cut in its middle to about [length] characters, so both ends
/// show: "a-very-long-na…ame.md".
String middleCut(String text, int length) {
  if (text.characters.length <= length) return text;
  final chars = text.characters.toList();
  final keep = length - 1;
  final head = (keep / 2).ceil();
  final tail = keep - head;
  return '${chars.take(head).join()}…${chars.skip(chars.length - tail).join()}';
}

/// A closed review row's own Review: the file's type glyph and "Review",
/// filled, which opens the file at once ([openReviewOf]); a finger's
/// target on touch.
class ReviewRowButton extends StatelessWidget {
  const ReviewRowButton({super.key, required this.item, required this.entry});

  final NeedsYouItem item;
  final Entry entry;

  @override
  Widget build(BuildContext context) => Button(
    label: 'Review',
    filled: true,
    glyph: (color) => ExtensionGlyph(
      icon: reviewGlyphFor(entry.askPerson.reviewPath),
      name: '',
      color: color,
      size: 14,
    ),
    onPressed: () => openReviewOf(context, item, entry),
  );
}

/// A file's glyph by its kind, in a square; a picture's thumbnail once its
/// preview is here (from this device's cache first), nothing waiting on
/// it.
class _FileThumb extends StatefulWidget {
  const _FileThumb({required this.path, required this.size});

  final String path;
  final double size;

  /// Thumbnails fetched, by computer and path, the latest last.
  static final _kept = <String, Uint8List>{};

  @override
  State<_FileThumb> createState() => _FileThumbState();
}

class _FileThumbState extends State<_FileThumb> {
  Uint8List? _bytes;
  String? _asked;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _ask();
  }

  @override
  void didUpdateWidget(_FileThumb old) {
    super.didUpdateWidget(old);
    if (old.path != widget.path) _ask();
  }

  void _ask() {
    final path = widget.path;
    final computer = FilesOn.of(context);
    final key = computer.isEmpty ? path : '$computer:$path';
    if (_asked == key) return;
    _asked = key;
    _bytes = _FileThumb._kept[key];
    if (_bytes != null || viewerKindFor(path) != 'image') return;
    final ratio = MediaQuery.devicePixelRatioOf(context);
    unawaited(_fetch(AppScope.of(context), path, computer, key, ratio));
  }

  Future<void> _fetch(
    Backend backend,
    String path,
    String computer,
    String key,
    double ratio,
  ) async {
    final side = (widget.size * ratio).round() * 2;
    final box = (width: side, height: side);
    final variants = [previewVariant(box), originalVariant];
    try {
      // Another computer's files aren't kept on this device.
      final cache = computer.isEmpty ? FileCache.of(backend) : null;
      final found = await cache?.lookup(backend, path, variants);
      if (found != null) {
        try {
          return _show(key, (await found.kept.read()).data);
        } on Exception {
          await cache?.drop(path);
        }
      }
      final content = await backend.readFile(
        path,
        computerId: computer,
        preview: box,
        maxBytes: 4 * 1024 * 1024,
      );
      if (content.error.isNotEmpty || content.truncated) return;
      _show(key, content.data);
      unawaited(
        cache?.keepRead(
          path,
          content.isPreview ? variants.first : originalVariant,
          content,
        ),
      );
    } on Exception {
      // The glyph stays.
    }
  }

  void _show(String key, List<int> data) {
    final bytes = data is Uint8List ? data : Uint8List.fromList(data);
    _FileThumb._kept[key] = bytes;
    while (_FileThumb._kept.length > 24) {
      _FileThumb._kept.remove(_FileThumb._kept.keys.first);
    }
    if (mounted && _asked == key) setState(() => _bytes = bytes);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final size = widget.size;
    final bytes = _bytes;
    return SizedBox.square(
      dimension: size,
      child: bytes != null
          ? ClipRRect(
              borderRadius: BorderRadius.circular(Radii.control / 2),
              child: Image.memory(
                bytes,
                fit: BoxFit.cover,
                cacheWidth: (size * MediaQuery.devicePixelRatioOf(context))
                    .round(),
                gaplessPlayback: true,
                errorBuilder: (context, error, stack) => _glyph(palette),
              ),
            )
          : _glyph(palette),
    );
  }

  Widget _glyph(Palette palette) => DecoratedBox(
    decoration: BoxDecoration(
      color: palette.selected,
      borderRadius: BorderRadius.circular(Radii.control / 2),
    ),
    child: Center(
      child: ExtensionGlyph(
        icon: reviewGlyphFor(widget.path),
        name: '',
        color: palette.textMuted,
        size: widget.size * 0.45,
      ),
    ),
  );
}
