import 'dart:async';

import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'controls.dart';
import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale;
import 'protocol/factory/v1/factory.pb.dart';

/// One bar in a reviewed file's margin: the blocks (a Markdown file's
/// formatted blocks, or a plain file's lines) from [first] to [last] that
/// changed, or, as a [gap], where text was only taken out: before block
/// [first] (one past the last block when it ended the file).
typedef ChangeBar = ({int first, int last, bool gap});

/// The bars for changed [spans] (first and last block each) and removals
/// before the blocks in [gaps], in the file's order: changes that touch the
/// same block are one bar and count once, and a removal inside a changed
/// stretch is part of it.
List<ChangeBar> changeBars(
  Iterable<({int first, int last})> spans,
  Iterable<int> gaps,
) {
  final sorted = spans.toList()..sort((a, b) => a.first.compareTo(b.first));
  final bars = <ChangeBar>[];
  for (final span in sorted) {
    final last = bars.isEmpty ? null : bars.last;
    if (last != null && span.first <= last.last) {
      bars[bars.length - 1] = (
        first: last.first,
        last: span.last > last.last ? span.last : last.last,
        gap: false,
      );
    } else {
      bars.add((first: span.first, last: span.last, gap: false));
    }
  }
  final changed = List.of(bars);
  for (final at in gaps.toSet()) {
    final inside = changed.any((bar) => at >= bar.first && at <= bar.last);
    if (!inside) bars.add((first: at, last: at, gap: true));
  }
  bars.sort((a, b) {
    final order = a.first.compareTo(b.first);
    if (order != 0) return order;
    // A removal before a block comes before that block's change.
    return (a.gap ? 0 : 1).compareTo(b.gap ? 0 : 1);
  });
  return bars;
}

/// The bars for [changes] in a Markdown file's formatted view, whose
/// blocks start at [bases] in its plain text and run [lengths] long: by
/// each change's `rendered` anchor; a change that doesn't show there (no
/// anchor) has no bar and isn't counted.
List<ChangeBar> renderedBars(
  List<ReviewChange> changes,
  List<int> bases,
  List<int> lengths,
) {
  final spans = <({int first, int last})>[];
  final gaps = <int>[];
  for (final change in changes) {
    if (!change.hasRendered()) continue;
    final start = change.rendered.start;
    final end = change.rendered.end;
    if (start == end) {
      var at = 0;
      while (at < bases.length && bases[at] < start) {
        at++;
      }
      gaps.add(at);
      continue;
    }
    int? first;
    int? last;
    for (var i = 0; i < bases.length; i++) {
      final from = bases[i];
      final to = from + lengths[i];
      if (from < end && (to > start || (lengths[i] == 0 && from >= start))) {
        first ??= i;
        last = i;
      }
    }
    if (first != null) spans.add((first: first, last: last!));
  }
  return changeBars(spans, gaps);
}

/// The bars for [changes] in a file shown by its lines (from 0), by each
/// change's first line and how many.
List<ChangeBar> lineBars(List<ReviewChange> changes) => changeBars(
  [
    for (final change in changes)
      if (change.lines > 0)
        (
          first: change.firstLine - 1,
          last: change.firstLine - 1 + change.lines - 1,
        ),
  ],
  [
    for (final change in changes)
      if (change.lines == 0) change.firstLine - 1,
  ],
);

/// A review card's file as it changed since the person last answered on it
/// (AskPerson.review_since): what changed, asked of Claktory once, and the
/// way through it. The viewer showing the file draws the bars and says
/// how to bring each into view ([attach]); [first] and [next] move to them.
class ReviewChanges extends ChangeNotifier {
  ReviewChanges(
    this.backend, {
    required this.agentId,
    required this.seq,
    required this.since,
    required this.color,
  });

  final Backend backend;
  final String agentId;
  final Int64 seq;
  final ReviewSince since;

  /// The asking agent's color, the bars'.
  final Color color;

  /// Claktory kept the text last seen, so it can say what changed; when
  /// false, only that it changed.
  bool get diffable => since.diffable;

  ReviewFileDiff? _diff;

  /// What changed, once asked; null before, or when it couldn't be read.
  ReviewFileDiff? get diff => _diff;

  Future<void>? _loading;
  var _disposed = false;

  /// Asks Claktory what changed, once.
  Future<void> load() => _loading ??= _fetch();

  Future<void> _fetch() async {
    if (!diffable) return;
    try {
      final diff = await backend.diffReviewFile(agentId, seq);
      if (_disposed) return;
      _diff = diff;
      notifyListeners();
    } on RequestFailure {
      // Said by the line alone: it changed, with no way through.
    }
  }

  Object? _owner;
  int _count = 0;
  void Function(int bar)? _reveal;

  /// The viewer showing the file has [count] bars, and [reveal] brings one
  /// into view.
  void attach(Object owner, int count, void Function(int bar) reveal) {
    final changed = _owner != owner || _count != count;
    _owner = owner;
    _count = count;
    _reveal = reveal;
    if (_index != null && _index! >= count) _index = null;
    if (changed) _notify();
  }

  void detach(Object owner) {
    if (_owner != owner) return;
    _owner = null;
    _count = 0;
    _reveal = null;
    _index = null;
    _notify();
  }

  void _notify() {
    if (_disposed) return;
    // Told while the viewer builds: after the frame.
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!_disposed) notifyListeners();
    });
  }

  /// How many bars the file shows: 0 until it's read and laid out, or when
  /// no change shows.
  int get count => _count;

  int? _index;

  /// The bar last brought into view.
  int? get index => _index;

  /// Brings bar [bar] into view.
  void goTo(int bar) {
    final reveal = _reveal;
    if (reveal == null || bar < 0 || bar >= _count) return;
    _index = bar;
    reveal(bar);
    notifyListeners();
  }

  /// The first change, once known.
  Future<void> first() async {
    await load();
    goTo(0);
  }

  /// The next change, round to the first after the last.
  void next() => goTo(_index == null ? 0 : (_index! + 1) % _count);

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }
}

/// The review's [ReviewChanges] for the viewer below, which draws them.
class ReviewChangesScope extends InheritedNotifier<ReviewChanges> {
  const ReviewChangesScope({
    super.key,
    required ReviewChanges changes,
    required super.child,
  }) : super(notifier: changes);

  static ReviewChanges? of(BuildContext context) => context
      .dependOnInheritedWidgetOfExactType<ReviewChangesScope>()
      ?.notifier;
}

/// What a text or Markdown viewer below shows first, inside its own
/// scroll, so it goes with the file (a phone's changed line, say).
class ViewerLeading extends InheritedWidget {
  const ViewerLeading({super.key, required this.leading, required super.child});

  final Widget leading;

  static Widget? of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<ViewerLeading>()?.leading;

  @override
  bool updateShouldNotify(ViewerLeading old) => old.leading != leading;
}

/// Above a reviewed file that changed since the person last answered on
/// it: says so, and, where the changes are known, which one is in view and
/// Next change.
class ChangedSinceLine extends StatelessWidget {
  const ChangedSinceLine({super.key, required this.changes});

  final ReviewChanges changes;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return ListenableBuilder(
      listenable: changes,
      builder: (context, _) {
        final count = changes.count;
        final index = changes.index;
        return Container(
          key: const ValueKey('changed-since'),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.l,
            vertical: Space.s,
          ),
          decoration: BoxDecoration(
            border: Border(bottom: BorderSide(color: palette.hairline)),
          ),
          child: Wrap(
            spacing: Space.m,
            runSpacing: Space.xs,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Text(
                'This changed since you last looked.',
                style: type.body.copyWith(color: palette.text),
              ),
              if (count > 0) ...[
                Text(
                  index == null
                      ? (count == 1 ? '1 change' : '$count changes')
                      : '${index + 1} of $count',
                  key: const ValueKey('changed-since-count'),
                  style: type.caption.copyWith(color: palette.textMuted),
                ),
                Button(label: 'Next change', onPressed: changes.next),
              ],
            ],
          ),
        );
      },
    );
  }
}

/// A change bar's width, and a removal's height, in the margin.
const changeBarWidth = 3.0;
const changeGapHeight = 8.0;

/// Paints the change bars at [rects] (made at paint time, from where the
/// changed blocks are laid out) in [color].
class ChangeBarsPainter extends CustomPainter {
  ChangeBarsPainter({required this.color, required this.rects, super.repaint});

  final Color color;
  final List<Rect> Function() rects;

  @override
  void paint(Canvas canvas, Size size) {
    final paint = Paint()..color = color;
    for (final rect in rects()) {
      canvas.drawRRect(
        RRect.fromRectAndRadius(
          rect,
          const Radius.circular(changeBarWidth / 2),
        ),
        paint,
      );
    }
  }

  @override
  bool shouldRepaint(ChangeBarsPainter old) => true;
}
