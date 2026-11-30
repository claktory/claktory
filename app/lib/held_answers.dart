// Undo after a misclick: an answer made on this device, held by its
// Claktory for a few seconds before it goes (Backend.heldHere), matched to
// the Needs you item it answers, so whatever shows that item's end can
// offer Undo.
import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'inbox.dart' show NeedsYouItem, NeedsYouKind;
import 'protocol/factory/v1/factory.pb.dart';

/// What Undo says once the answer it would take back has gone.
const alreadySentWords = 'Already sent';

/// This device's answer to [item] that its Claktory holds now, the newest
/// if several: what Undo takes back. Null when there's none (answered
/// elsewhere, gone already, or never held).
HeldHere? heldAnswerTo(Backend backend, NeedsYouItem item) {
  final listed = {
    for (final held in backend.workspace.workspace.heldAnswers) held.id: held,
  };
  for (final here in backend.heldHere.value.reversed) {
    final held = listed[here.id];
    if (held != null && heldAnswers(held, item)) return here;
  }
  return null;
}

/// Whether [held] answers [item].
bool heldAnswers(HeldAnswer held, NeedsYouItem item) => switch (item.kind) {
  NeedsYouKind.entry =>
    held.agentId == item.agentId &&
        held.chatId.isEmpty &&
        held.seq.toInt() == item.seq,
  NeedsYouKind.chat =>
    held.chatId == item.chatId && held.seq.toInt() == item.seq,
  NeedsYouKind.pipeHeld || NeedsYouKind.pipeUnanswered =>
    held.pipeId == item.pipeId && held.seq.toInt() == item.seq,
  NeedsYouKind.pipeApproval ||
  NeedsYouKind.pipeIdentity ||
  NeedsYouKind.pipeLoop => held.pipeId == item.pipeId,
  NeedsYouKind.device => held.targetId == item.sessionId,
  _ => false,
};

/// The card [item] shows ([entry], its entry), as [Backend.answering]
/// names it; null for anything that isn't one of the cards answered so.
String? answeringCard(NeedsYouItem item, Entry? entry) {
  if (item.kind != NeedsYouKind.entry && item.kind != NeedsYouKind.chat) {
    return null;
  }
  if (entry != null && entry.hasProposal()) {
    return proposalCard(
      agentId: item.chatId.isEmpty ? item.agentId : '',
      chatId: item.chatId,
      id: entry.proposal.id,
    );
  }
  if (entry != null && entry.hasSecretRequest()) {
    return secretRequestCard(item.agentId, entry.secretRequest.id);
  }
  return item.kind == NeedsYouKind.entry
      ? entryCard(item.agentId, item.seq)
      : null;
}

/// How long a Claktory holds this device's answers for Undo: long enough
/// to see the receipt and change one's mind, and longer while a screen
/// reader reads it out.
Duration answerHoldFor({required bool screenReader}) =>
    Duration(seconds: screenReader ? 30 : 6);

/// Asks each of [backends] to hold this device's answers for Undo, for
/// [answerHoldFor] as the screen reader is on or off now.
class AnswerHolds extends StatelessWidget {
  const AnswerHolds({super.key, required this.backends, required this.child});

  final List<Backend> backends;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final hold = answerHoldFor(
      screenReader: MediaQuery.accessibleNavigationOf(context),
    );
    for (final backend in backends) {
      backend.setAnswerHold(hold);
    }
    return child;
  }
}
