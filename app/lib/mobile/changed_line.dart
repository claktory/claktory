// A reworked file under review on a phone: the line at the top of its page
// saying it changed since the person last answered on it, which takes them
// to the first change. Only the backend says it changed (review_since),
// never the app's guess.
import 'package:fixnum/fixnum.dart' show Int64;
import 'package:flutter/widgets.dart';

import '../controls.dart' show ExtensionGlyph, Pressable;
import '../identity.dart';
import '../protocol/factory/v1/factory.pb.dart';
import '../review_answer.dart' show PendingReview;
import '../review_changes.dart'
    show ReviewChanges, ReviewChangesScope, ViewerLeading;
import '../scope.dart';
import '../selection.dart' show Unselectable;
import 'metrics.dart';
import 'viewer_chrome.dart' show ChromeFollowers;

/// The words of [PhoneChangedLine].
const changedSinceWords = 'This changed since you last looked.';

/// What VoiceOver and TalkBack call [PhoneChangedLine]'s action.
const changedSinceAction = 'Go to the first change';

/// The most [PhoneChangedLine]'s words grow over a picture, a PDF or a
/// video, which can't scroll it away: two lines at the largest sizes.
const overMediaMostScale = 1.5;

/// Whether [ask], a review card, shows [PhoneChangedLine]: its file reads
/// otherwise than when the person last answered on it.
bool showsChangedLine(AskPerson ask) => ask.hasReviewSince();

/// "This changed since you last looked.", a finger's height at least, to
/// go at the top of the file's page and scroll away with it. A tap goes to
/// the first change ([onGo]); with no change to go to (a file Claktory
/// can't compare, a picture say), it only says so.
class PhoneChangedLine extends StatelessWidget {
  const PhoneChangedLine({super.key, required this.onGo, this.inset = true});

  /// Shows the first change; null where there's none to show.
  final VoidCallback? onGo;

  /// Inside the file's margins, a rounded band with room under it; else
  /// edge to edge over the file, a hairline under it.
  final bool inset;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final target = Metrics.of(context).target;
    final go = onGo;
    Widget line(bool pressed) => Container(
      constraints: BoxConstraints(minHeight: target),
      padding: const EdgeInsets.symmetric(
        horizontal: Space.l,
        vertical: Space.s,
      ),
      decoration: BoxDecoration(
        color: Color.alphaBlend(
          palette.signal.withValues(alpha: pressed ? 0.16 : 0.08),
          palette.canvas,
        ),
        borderRadius: inset ? BorderRadius.circular(Radii.panel) : null,
        border: inset
            ? null
            : Border(bottom: BorderSide(color: palette.hairline)),
      ),
      child: Row(
        children: [
          Expanded(
            child: Text(
              changedSinceWords,
              style: type.body.copyWith(color: palette.text),
            ),
          ),
          if (go != null) ...[
            const SizedBox(width: Space.s),
            ExtensionGlyph(
              icon: 'arrow-down',
              name: '',
              color: palette.signal,
              size: 16 * glyphGrowth(context),
            ),
          ],
        ],
      ),
    );
    return Unselectable(
      child: Padding(
        padding: EdgeInsets.only(bottom: inset ? Space.m : 0),
        child: go == null
            ? Semantics(container: true, child: line(false))
            : Semantics(
                container: true,
                button: true,
                label: changedSinceAction,
                hint: changedSinceWords,
                excludeSemantics: true,
                onTap: go,
                child: Pressable(
                  onTap: go,
                  builder: (_, pressed) => line(pressed),
                ),
              ),
      ),
    );
  }
}

/// A file's viewer on a phone while [review] waits on it: when the file
/// changed since the person last answered on it, [PhoneChangedLine] first,
/// inside a text or Markdown viewer's own scroll ([ViewerLeading]), above
/// any other, and the changes' bars ([ReviewChangesScope]). The viewer
/// keeps its place whether there's a question or not.
class PhoneReviewChanges extends StatefulWidget {
  const PhoneReviewChanges({
    super.key,
    required this.review,
    required this.agentId,
    required this.kind,
    required this.child,
  });

  /// The review waiting on the file; null when none does.
  final PendingReview? review;
  final String agentId;

  /// The viewer's kind: only text's and Markdown's scroll takes the line.
  final String kind;
  final Widget child;

  @override
  State<PhoneReviewChanges> createState() => _PhoneReviewChangesState();
}

class _PhoneReviewChangesState extends State<PhoneReviewChanges> {
  final _viewer = GlobalKey();
  ReviewChanges? _changes;

  /// [review]'s changes, made once per card and file version seen.
  ReviewChanges? _changesFor(PendingReview? review) {
    final ask = review?.ask;
    if (review == null || ask == null || !showsChangedLine(ask)) {
      _drop();
      return null;
    }
    final kept = _changes;
    if (kept != null &&
        kept.seq == Int64(review.seq) &&
        kept.since.seenSha256 == ask.reviewSince.seenSha256) {
      return kept;
    }
    _drop();
    final backend = AppScope.of(context);
    final agent = backend.workspace.agent(widget.agentId);
    return _changes = ReviewChanges(
      backend,
      agentId: widget.agentId,
      seq: Int64(review.seq),
      since: ask.reviewSince,
      color: agentColor(agent?.color ?? 'slate'),
    );
  }

  void _drop() {
    final old = _changes;
    _changes = null;
    if (old != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) => old.dispose());
    }
  }

  @override
  void dispose() {
    _changes?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final viewer = KeyedSubtree(key: _viewer, child: widget.child);
    final changes = _changesFor(widget.review);
    if (changes == null) return viewer;
    final scrolls = widget.kind == 'text' || widget.kind == 'markdown';
    // A way to the changes only once the viewer shows some: never on a
    // picture, a PDF or a video, nor when only Markdown's markup changed.
    final line = ListenableBuilder(
      listenable: changes,
      builder: (context, _) => PhoneChangedLine(
        onGo: changes.count > 0 ? () => changes.first() : null,
        inset: scrolls,
      ),
    );
    final scoped = ReviewChangesScope(
      changes: changes,
      child: scrolls ? ViewerLeading(leading: line, child: viewer) : viewer,
    );
    if (scrolls) return scoped;
    // Above a picture, a video or a PDF, which have no such scroll: it
    // comes and goes with the page's chrome, so a turned phone gives the
    // file the whole screen. Its words grow only so far there, so at the
    // largest sizes the file keeps most of an upright phone too.
    final chrome = ChromeFollowers.of(context);
    final fixed = MediaQuery.withClampedTextScaling(
      maxScaleFactor: overMediaMostScale,
      child: line,
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (chrome == null)
          fixed
        else
          ValueListenableBuilder<bool>(
            valueListenable: chrome,
            builder: (context, shown, line) =>
                shown ? line! : const SizedBox.shrink(),
            child: fixed,
          ),
        Expanded(child: scoped),
      ],
    );
  }
}
