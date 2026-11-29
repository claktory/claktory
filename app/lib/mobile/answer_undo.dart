// Undo after a mistaken tap, on a phone: an answer made here that its
// Claktory holds for a few seconds before it goes (Backend.heldHere) shows
// at the foot of the screen, wherever it was made (Needs you, a
// conversation's card, a review), saying what it did, with Undo, until it
// goes. Undone, the request waits again, with the words that went with it
// back in its field; too late, the bar says it was already sent.

import 'dart:async';

import 'package:flutter/widgets.dart';

import '../backend.dart';
import '../card_answer.dart' show CardDrafts, cardKey;
import '../held_answers.dart' show alreadySentWords;
import '../inbox.dart' show NeedsYouItem;
import '../needs_you_entries.dart' show NeedsYouEntries;
import '../needs_you_focus.dart' show focusEnded, heldCopy;
import '../protocol/factory/v1/factory.pb.dart';
import '../scope.dart';
import 'haptics.dart';
import 'move_undo.dart' show PhoneFootBar, UndoBar;
import 'navigation.dart';

/// How long the bar says why Undo didn't take ("Already sent").
const answerUndoNoteFor = Duration(seconds: 3);

/// The foot bar for this device's newest held answer: what it did and to
/// whose request, and Undo while it's held.
class PhoneAnswerUndo extends StatefulWidget {
  const PhoneAnswerUndo({super.key});

  @override
  State<PhoneAnswerUndo> createState() => _PhoneAnswerUndoState();
}

class _PhoneAnswerUndoState extends State<PhoneAnswerUndo> {
  Backend? _backend;

  /// The held answer whose bar was swiped away: it goes as it would.
  String? _putAway;

  /// Undo pressed on it, waiting for its Claktory.
  String? _undoing;

  /// Why Undo didn't take, for a moment.
  String? _note;
  Timer? _noteEnds;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final backend = AppScope.of(context);
    if (identical(backend, _backend)) return;
    _backend?.heldHere.removeListener(_changed);
    _backend?.workspace.removeListener(_changed);
    _backend = backend
      ..heldHere.addListener(_changed)
      ..workspace.addListener(_changed);
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    _backend?.heldHere.removeListener(_changed);
    _backend?.workspace.removeListener(_changed);
    _noteEnds?.cancel();
    super.dispose();
  }

  Future<void> _undo(Backend backend, HeldHere held) async {
    if (_undoing != null) return;
    unawaited(Haptics.selection());
    setState(() => _undoing = held.id);
    try {
      await backend.undoAnswer(held.id);
    } on RequestFailure catch (failure) {
      _say(failure is AlreadySent ? alreadySentWords : failure.message);
      return;
    } finally {
      if (mounted) setState(() => _undoing = null);
    }
    _wordsBack(backend, held.request);
  }

  /// The words that went with the answer, back in its card's field, unless
  /// something is typed there already.
  void _wordsBack(Backend backend, ClientMessage request) {
    if (!request.hasAnswerAsk()) return;
    final answer = request.answerAsk;
    if (answer.text.isEmpty) return;
    final entry = NeedsYouEntries.of(backend)
        .entryOf(NeedsYouItem.entry(answer.agentId, answer.seq.toInt()));
    if (entry == null || !entry.hasAskPerson()) return;
    final field = CardDrafts.of(backend)
        .field(cardKey(answer.agentId, entry.askPerson.id));
    if (field.text.trim().isEmpty) field.text = answer.text;
  }

  void _say(String words) {
    if (!mounted) return;
    _noteEnds?.cancel();
    setState(() => _note = words);
    _noteEnds = Timer(answerUndoNoteFor, () {
      if (mounted) setState(() => _note = null);
    });
  }

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    final routes = PhoneRoutes.of(context);
    final drawer = routes != null && routes.drawerOpen;
    final held = backend.heldHere.value.lastOrNull;
    final note = _note;
    final Widget? bar;
    if (drawer) {
      bar = null;
    } else if (held != null && held.id != _putAway) {
      final words = answerUndoWords(backend, held);
      bar = UndoBar(
        title: words.title,
        says: words.says,
        hint: 'You can undo this for a few seconds.',
        onUndo: _undoing == null ? () => unawaited(_undo(backend, held)) : null,
      );
    } else if (note != null) {
      bar = UndoBar(title: note, says: '', onUndo: null);
    } else {
      bar = null;
    }
    return PhoneFootBar(
      onPutAway: () {
        _noteEnds?.cancel();
        setState(() {
          _putAway = held?.id;
          _note = null;
        });
      },
      child: bar,
    );
  }
}

/// What a held answer did ("Approved", "Dismissed"), in its card's words,
/// and whose request it answered, with the request's title when it has one.
({String title, String says}) answerUndoWords(Backend backend, HeldHere held) {
  final workspace = backend.workspace.workspace;
  HeldAnswer? listed;
  for (final answer in workspace.heldAnswers) {
    if (answer.id == held.id) listed = answer;
  }
  final request = held.request;
  final agentId = request.hasAnswerAsk()
      ? request.answerAsk.agentId
      : listed?.agentId ?? '';
  final seq = request.hasAnswerAsk()
      ? request.answerAsk.seq.toInt()
      : listed?.seq.toInt() ?? 0;
  var who = '';
  for (final agent in workspace.agents) {
    if (agent.id == agentId) who = agent.name;
  }
  for (final chat in workspace.chats) {
    if (listed != null && chat.id == listed.chatId) who = chat.title;
  }
  for (final pipe in workspace.pipes) {
    if (listed != null && pipe.id == listed.pipeId) who = pipe.name;
  }
  final entry = agentId.isEmpty
      ? null
      : NeedsYouEntries.of(backend).entryOf(NeedsYouItem.entry(agentId, seq));
  final title = entry != null
      ? focusEnded(heldCopy(entry, request), here: true, who: who)
      : _answered(request);
  final asked = entry != null && entry.hasAskPerson()
      ? entry.askPerson.title
      : '';
  return (
    title: title,
    says: [who, asked].where((part) => part.isNotEmpty).join(' · '),
  );
}

/// What [request] did, read from it alone: its card isn't here.
String _answered(ClientMessage request) {
  if (request.hasAnswerAsk()) {
    final answer = request.answerAsk;
    if (answer.reply) return 'Replied';
    if (answer.resolve) return 'Resolved';
    if (answer.dismiss) return 'Dismissed';
    return 'Answered';
  }
  if (request.hasDecideProposal()) {
    return request.decideProposal.approve ? 'Approved' : 'Dismissed';
  }
  return 'Answered';
}
