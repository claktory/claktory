import 'dart:async';
import 'dart:io' show FileSystemException;
import 'dart:math' as math;

import 'package:flutter/services.dart' show TextInputAction;
import 'package:flutter/widgets.dart';

import '../backend.dart';
import '../card_files.dart';
import '../characters/character.dart';
import '../controls.dart';
import '../decision.dart' show SubmitButton, commentTyped;
import '../dictation.dart';
import '../identity.dart';
import '../protocol/factory/v1/factory.pb.dart';
import '../outbox.dart' show decisionWaiting;
import '../review_tile.dart' show ReviewFileCheck;
import '../card_answer.dart' show CardDrafts, cardKey;
import '../review_answer.dart'
    show
        PendingReview,
        ReviewAnswering,
        ReviewMovedOn,
        ReviewMoves,
        ReviewTalk,
        ReviewWatch,
        finishReview,
        reviewFailure,
        reviewHeld,
        reviewWaits,
        sendReview;
import '../scope.dart';
import '../visible_codes.dart' show proseCodes;
import 'changed_line.dart' show PhoneReviewChanges;
import 'drawer.dart' show largeText;
import 'haptics.dart';
import 'input.dart';
import 'metrics.dart' show TypeScale;
import 'viewer_chrome.dart' show ChromeFollowers, ChromeShown;

/// A file's viewer on a phone, and at its foot, while [agentId] waits for
/// the person's review of it, the answer: who asks and what, then a field
/// that's always open. With nothing typed, Approve (or Send, for a
/// question that wants words) and Dismiss, quieter. Once a comment is
/// typed, one Submit (Return too) sends it as a reply, never a yes or a
/// no; a question that wants words keeps Send and Dismiss. Answered, the viewer closes ([finishReview]),
/// back where the person was. Comments on the file, a passage, a spot on a
/// picture or a moment of a video, go with the answer.
class PhoneReviewBar extends StatefulWidget {
  const PhoneReviewBar({
    super.key,
    required this.agentId,
    required this.path,
    required this.child,
    this.kind = '',
  });

  final String agentId;
  final String path;

  /// The viewer: it keeps its place in the tree whether a question waits
  /// or not, so a video or a PDF keeps where it was.
  final Widget child;

  /// The viewer's kind ("text", "image"…): those that take comments say
  /// where they go.
  final String kind;

  @override
  State<PhoneReviewBar> createState() => _PhoneReviewBarState();
}

class _PhoneReviewBarState extends State<PhoneReviewBar> {
  /// The question waiting on the file, as the agent's entries come.
  ReviewWatch? _watch;

  /// What's typed, each card's own draft ([CardDrafts]): a card closed
  /// while the bar held it leaves its words with it, never in the next
  /// card's field, where they'd answer the wrong question; kept while the
  /// app runs, wherever the card's reopened.
  final _answers = <TextEditingController>{};

  TextEditingController _answerFor(PendingReview ask) {
    final field = CardDrafts.of(_watch!.backend)
        .field(cardKey(widget.agentId, ask.ask.id));
    if (_answers.add(field)) field.addListener(_changed);
    return field;
  }

  final _focus = FocusNode();

  /// Whether the file's chrome shows ([ChromeFollowers]): on a turned
  /// phone the bar goes with it, back on a tap.
  final _chromeShown = ChromeShown();

  /// Something in the bar has the focus: its field, or a recording.
  var _barFocused = false;

  /// Whether the bar moved on to its card by itself.
  final _moves = ReviewMoves();
  var _busy = false;
  String? _error;

  /// Whether the file opens, so Approve can wait until it does.
  ReviewFileCheck? _opens;

  /// The request the file was last checked for, by its seq and revision:
  /// asked again, it's checked again.
  (int, int)? _checkedFor;

  @override
  void initState() {
    super.initState();
    _chromeShown.addListener(_changed);
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _rewatch();
  }

  @override
  void didUpdateWidget(PhoneReviewBar old) {
    super.didUpdateWidget(old);
    if (old.agentId != widget.agentId || old.path != widget.path) _rewatch();
  }

  void _rewatch() {
    final backend = AppScope.of(context);
    final watch = _watch;
    if (watch != null &&
        watch.backend == backend &&
        watch.agentId == widget.agentId &&
        watch.path == widget.path) {
      return;
    }
    watch?.dispose();
    _watch = ReviewWatch(backend, widget.agentId, widget.path)
      ..addListener(_changed);
    _opens?.removeListener(_changed);
    _opens = ReviewFileCheck.of(backend)..addListener(_changed);
    _checkedFor = null;
  }

  String get _computerId =>
      _watch?.backend.workspace.agent(widget.agentId)?.computerId ?? '';

  /// Why Approve waits: the file doesn't open. Null when it does, or when
  /// the answer is words (a question that wants them).
  String? _unopened(PendingReview ask) => ask.ask.wantsText
      ? null
      : _opens?.line(widget.path, computerId: _computerId);

  void _checkFile(PendingReview ask) {
    final at = (ask.seq, ask.ask.revision);
    if (at == _checkedFor) return;
    _checkedFor = at;
    unawaited(_opens?.check(widget.path, computerId: _computerId));
  }

  @override
  void dispose() {
    _watch?.dispose();
    _opens?.removeListener(_changed);
    // The drafts are the cards': they stay.
    for (final answer in _answers) {
      answer.removeListener(_changed);
    }
    _focus.dispose();
    _chromeShown.dispose();
    super.dispose();
  }

  /// Answers [ask]: Approve with nothing typed, the words a question that
  /// wants them asked for, Dismiss, or a typed comment as a reply,
  /// which carries out nothing. A failure keeps the words and says so
  /// under the field.
  Future<void> _send(PendingReview ask, {bool dismiss = false}) async {
    final answer = _answerFor(ask);
    if (_busy || _held(ask)) return;
    // What was pressed: Approve stays a yes when words said meanwhile
    // come into the field, and they go with it.
    final reply =
        !dismiss && !ask.ask.wantsText && answer.text.trim().isNotEmpty;
    if (!await cardWordsIn(this, answer) || _busy || _held(ask)) return;
    final text = answer.text.trim();
    if (!dismiss && ask.ask.wantsText && text.isEmpty) return;
    if (!dismiss && !reply && _unopened(ask) != null) return;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final watch = _watch!;
      // The card as the bar shows it, and its talk.
      await sendReview(
        watch.backend,
        widget.agentId,
        ask,
        refresh: () => watch.refresh(ask.seq),
        text: text,
        dismiss: dismiss,
        reply: reply,
        // Cut off: "Not sent yet", and it goes once the connection's back.
        onWaiting: () {
          if (mounted) setState(() => _error = decisionWaiting);
        },
      );
    } on RequestFailure catch (failure) {
      unawaited(Haptics.warning());
      if (mounted) {
        setState(() {
          _busy = false;
          // Its agent changed it meanwhile: the bar shows the new one.
          _error = reviewFailure(failure);
        });
      }
      return;
    } on FileSystemException catch (error) {
      // A file to go with it couldn't be read.
      unawaited(Haptics.warning());
      if (mounted) {
        setState(() {
          _busy = false;
          _error = cardFilesFailure(error);
        });
      }
      return;
    }
    unawaited(dismiss ? Haptics.light() : Haptics.success());
    if (!mounted) return;
    _focus.unfocus();
    answer.clear();
    setState(() {
      _busy = false;
      _error = null;
    });
    // Its pane closes, everywhere, and this page with it; back where the
    // person pressed Review.
    await finishReview(context, widget.agentId, widget.path);
  }

  /// A reply has [ask] wait on its agent: the bar holds, nothing to send
  /// until the agent answers.
  bool _held(PendingReview ask) {
    final backend = _watch?.backend;
    return backend == null || !reviewWaits(backend, widget.agentId, ask.seq);
  }

  @override
  Widget build(BuildContext context) {
    final ask = _watch?.pending;
    final agent = _watch?.backend.workspace.agent(widget.agentId);
    final asking = ask != null && agent != null;
    final media = MediaQuery.of(context);
    if (asking) _checkFile(ask);
    final shown = asking && !_away(media, ask);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Expanded(
          // The bar takes the keyboard's room: the viewer above it ends at
          // the bar either way. The same tree with or without a question,
          // so the viewer keeps its place.
          child: MediaQuery(
            data: shown
                ? media
                      .removeViewInsets(removeBottom: true)
                      .removePadding(removeBottom: true)
                : media,
            // Meanwhile nothing else is added to the file: no comments
            // on media.
            child: ChromeFollowers(
              shown: _chromeShown,
              child: ReviewAnswering(
                answering: asking,
                // A file reworked since the person last answered on it
                // says so first.
                child: PhoneReviewChanges(
                  review: ask,
                  agentId: widget.agentId,
                  kind: widget.kind,
                  child: widget.child,
                ),
              ),
            ),
          ),
        ),
        if (asking)
          Offstage(
            offstage: !shown,
            child: Focus(
              canRequestFocus: false,
              skipTraversal: true,
              onFocusChange: (focused) => setState(() => _barFocused = focused),
              child: _bar(context, ask, agent),
            ),
          ),
      ],
    );
  }

  /// On a turned phone the bar goes with the file's chrome, so a video or
  /// a page has the short screen, and comes back on a tap; never while
  /// it's being used (words in it, a recording, an answer going) or with
  /// a screen reader on.
  bool _away(MediaQueryData media, PendingReview ask) =>
      media.size.width > media.size.height &&
      !_chromeShown.value &&
      !_barFocused &&
      !_busy &&
      _error == null &&
      !commentTyped(_answerFor(ask)) &&
      !media.accessibleNavigation;

  Widget _bar(BuildContext context, PendingReview ask, Agent agent) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final name = agent.name;
    final answer = _answerFor(ask);
    final typed = commentTyped(answer);
    // Approve with nothing typed, unless the question wants words: then
    // Send, faint until there are some. A comment typed on one that
    // doesn't is a reply: Submit alone, Dismiss gone with Approve.
    final replying = typed && !ask.ask.wantsText;
    final held = _held(ask);
    final off = _busy || held;
    final unopened = _unopened(ask);
    final send = replying
        ? SubmitButton(onPressed: off ? null : () => unawaited(_send(ask)))
        : Button(
            label: ask.ask.wantsText ? 'Send' : 'Approve',
            primary: true,
            onPressed: off || ask.ask.wantsText && !typed || unopened != null
                ? null
                : () => unawaited(_send(ask)),
          );
    final dismiss = Button(
      label: 'Dismiss',
      onPressed: off ? null : () => unawaited(_send(ask, dismiss: true)),
    );
    final field = Semantics(
      hint: 'Return sends it to $name.',
      child: TextField(
        controller: answer,
        focusNode: _focus,
        placeholder: 'Your answer to $name',
        kind: InputKind.message,
        textInputAction: TextInputAction.send,
        // Return with nothing typed does nothing: Approve is its button.
        onSubmitted: (_) {
          if (answer.text.trim().isEmpty) {
            _focus.requestFocus();
            return;
          }
          unawaited(_send(ask));
        },
        minLines: 1,
        maxLines: 4,
      ),
    );
    // At the largest sizes, upright, the field over the two buttons; turned,
    // where height is short and width isn't, all of it one tight row under
    // the question's one line, so the file keeps room above the bar.
    final large = largeText(context);
    final size = MediaQuery.sizeOf(context);
    final turned = size.width > size.height;
    final stacked = large && !turned;
    final compact = large && turned;
    final asks = '$name asks you to review this';
    // Files with the answer, the card's: what was added on it comes
    // here too.
    final files = cardFilesKey(widget.agentId, ask.ask.id);
    void filesNote(String? note) {
      if (mounted) setState(() => _error = note);
    }

    final attach = CardAttachButton(
      card: files,
      enabled: !_busy,
      onNote: filesNote,
    );
    final keyboard = MediaQuery.viewInsetsOf(context).bottom;
    // A bar over the file, as iOS's toolbars: it grows with the text only
    // so far, so the file keeps its room at the largest sizes. A viewer's
    // page ends at the home indicator, not the keyboard: the bar rises by
    // the keyboard itself.
    // A page that runs edge to edge (a picture, a video) leaves the safe
    // areas to the bar: it keeps clear of the home indicator and, turned,
    // of the notch.
    final safe = MediaQuery.paddingOf(context);
    return Padding(
      padding: EdgeInsets.only(
        left: safe.left,
        right: safe.right,
        bottom: math.max(keyboard, safe.bottom),
      ),
      child: MediaQuery.withClampedTextScaling(
        maxScaleFactor: compact ? 1.5 : 2,
        child: Semantics(
          container: true,
          explicitChildNodes: true,
          child: Container(
            key: const ValueKey('phone-review-bar'),
            decoration: BoxDecoration(
              color: palette.canvas,
              border: Border(top: BorderSide(color: palette.hairline)),
            ),
            padding: const EdgeInsets.fromLTRB(
              Space.m,
              Space.s,
              Space.m,
              Space.s,
            ),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                // At the largest sizes the question alone, so the file
                // keeps some room above it.
                if (!stacked && !compact || ask.ask.title.isEmpty)
                  Row(
                    children: [
                      ExcludeSemantics(
                        child: AgentCharacter(agent: agent, size: 20),
                      ),
                      const SizedBox(width: Space.s),
                      Expanded(
                        child: Text(
                          asks,
                          maxLines: stacked ? 1 : 2,
                          overflow: TextOverflow.ellipsis,
                          style: type.secondary.copyWith(
                            color: palette.textMuted,
                          ),
                        ),
                      ),
                      if (!stacked && !compact && !replying) ...[
                        const SizedBox(width: Space.s),
                        dismiss,
                      ],
                    ],
                  ),
                if (_moves.movedTo(widget.agentId, ask.seq)) ...[
                  const SizedBox(height: Space.xs),
                  ReviewMovedOn(name: name),
                ],
                if (ask.ask.title.isNotEmpty) ...[
                  if (!stacked) const SizedBox(height: Space.xs),
                  // The agent's words: what reorders them shows by its code
                  // (proseCodes).
                  Text(
                    proseCodes(ask.ask.title),
                    maxLines: compact
                        ? 1
                        : stacked
                        ? 2
                        : 3,
                    overflow: TextOverflow.ellipsis,
                    semanticsLabel: stacked || compact
                        ? '$asks: ${proseCodes(ask.ask.title)}'
                        : null,
                    style: type.body.copyWith(color: palette.text),
                  ),
                ],
                if (!stacked && !compact && ask.ask.body.isNotEmpty)
                  Text(
                    ask.ask.body,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: type.secondary.copyWith(color: palette.textMuted),
                  ),
                // What was said on its card since the person saw it, the
                // newest showing: so "Look at it again" shows what changed.
                ReviewTalk(
                  agentId: widget.agentId,
                  review: ask,
                  agent: agent,
                  name: name,
                  maxHeight: compact
                      ? 48
                      : stacked
                      ? 72
                      : 96,
                ),
                const SizedBox(height: Space.s),
                // Or said: the mic puts what's said in, to check first.
                if (stacked) ...[
                  Dictation(
                    controller: answer,
                    focusNode: _focus,
                    enabled: !_busy,
                    trailing: attach,
                    child: field,
                  ),
                  CardFileChips(card: files, busy: _busy),
                  const SizedBox(height: Space.s),
                  Row(
                    children: [
                      if (!replying) ...[
                        Expanded(child: dismiss),
                        const SizedBox(width: Space.s),
                      ],
                      Expanded(child: send),
                    ],
                  ),
                ] else
                  Dictation(
                    controller: answer,
                    focusNode: _focus,
                    enabled: !_busy,
                    // The answer's button last, under the thumb.
                    trailing: Row(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.end,
                      children: [
                        attach,
                        const SizedBox(width: Space.xs),
                        if (compact && !replying) ...[
                          dismiss,
                          const SizedBox(width: Space.xs),
                        ],
                        send,
                      ],
                    ),
                    child: field,
                  ),
                if (!stacked) CardFileChips(card: files, busy: _busy),
                if (const {'text', 'image', 'video'}.contains(widget.kind)) ...[
                  const SizedBox(height: Space.xs),
                  Text(
                    'Your comments on the file go to $name with your answer.',
                    maxLines: compact ? 1 : null,
                    overflow: compact ? TextOverflow.ellipsis : null,
                    style: type.caption.copyWith(color: palette.textFaint),
                  ),
                ],
                if (_error ??
                        (held ? reviewHeld(ask.ask, name) : null) ??
                        unopened
                    case final error?) ...[
                  const SizedBox(height: Space.xs),
                  Text(
                    error,
                    style: type.secondary.copyWith(
                      color: error == decisionWaiting || _error == null
                          ? palette.textMuted
                          : palette.danger,
                    ),
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }
}
