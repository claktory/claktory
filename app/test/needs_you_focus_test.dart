import 'dart:io';

import 'package:factory_app/annotations.dart' show CommentPick, Commented;
import 'package:factory_app/attachments.dart' show FileDrop;
import 'package:factory_app/card_files.dart' show cardFilesKey;
import 'package:factory_app/connections.dart';
import 'package:factory_app/controls.dart'
    show Button, CogGlyph, GlyphButton, WindowDrag;
import 'package:factory_app/recovery_key.dart' show SaveRecoveryKeyForm;
import 'package:factory_app/dictation.dart'
    show DictationHold, addingWords, transcribeRecording;
import 'package:factory_app/recorder.dart' show deviceRecorder;
import 'package:factory_app/voice.dart' show voiceMessagesOn;
import 'package:factory_app/voice_session.dart' show activeVoice;
import 'package:factory_app/drafts.dart';
import 'package:factory_app/main.dart' show FactoryApp;
import 'package:factory_app/message_box.dart' show MessageBox;
import 'package:factory_app/rail.dart' show DeviceDrafts;
import 'package:factory_app/review_answer.dart'
    show ReviewAnswering, forgetReviewChoices, reviewChosen;
import 'package:factory_app/card_answer.dart';
import 'package:factory_app/identity.dart' show Palette, Space, agentColors;
import 'package:factory_app/layout.dart' show layoutOf, open;
import 'package:factory_app/inbox.dart'
    show InboxView, NeedsYouCard, NeedsYouChip, NeedsYouList;
import 'package:factory_app/transcript.dart' show AgentTints;
import 'package:factory_app/needs_you_alerts.dart' show aboutThisDevice;
import 'package:factory_app/needs_you_entries.dart';
import 'package:factory_app/needs_you_focus.dart';
import 'package:factory_app/name_role_line.dart' show NameRoleLine;
import 'package:factory_app/pipes.dart' show PortalGlyph;
import 'package:factory_app/viewers/text.dart' show TextViewer;
import 'package:factory_app/viewers/file_cache.dart'
    show FileCache, fileCacheFolder, keepsFilesOf;
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/review_tile.dart' show reviewFileCheckEvery;
import 'package:fixnum/fixnum.dart';

import 'dart:async';

import 'package:factory_app/backend.dart' show RequestFailure;
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

import 'attachments_test.dart' show fromWindow;
import 'viewers_test.dart' show png;
import 'harness.dart' hide settle;
import 'voice_test.dart' show FakeRecorder, io;
import 'harness.dart' as harness show settle;

/// The harness's settle, then a frame more: a card publishes its answer
/// into the stage's dock after the frame it changed in (AnswerDock.publish),
/// and the bar draws it in the next.
Future<void> settle(WidgetTester tester) async {
  await harness.settle(tester);
  await tester.pump();
}

/// June and Mista, each waiting on cards at [june] and [mista] (seq: when
/// it came, in minutes ago), and [devices] waiting to be allowed.
Workspace _waiting({
  List<int> june = const [],
  List<int> mista = const [],
  List<String> devices = const [],
}) => Workspace(
  agents: [
    Agent(
      id: 'june',
      name: 'June',
      color: 'violet',
      waitingSeqs: [for (final seq in june) Int64(seq)],
    ),
    Agent(
      id: 'mista',
      name: 'Mista',
      color: 'green',
      waitingSeqs: [for (final seq in mista) Int64(seq)],
    ),
  ],
  remote: RemoteAccess(
    pendingDevices: [
      for (final id in devices)
        PendingDevice(deviceId: id, name: 'iPad', requestedMs: Int64(1)),
    ],
  ),
);

/// The tests' now: the moment they start, since the stage counts how long a
/// card has waited by the real clock. A fixed day would read older every
/// day the tests run.
final _base = DateTime.now();

/// A question at [seq] that came [minutesAgo] before [_base].
Entry _ask(int seq, int minutesAgo, {int revision = 0, bool text = false}) =>
    Entry(
      seq: Int64(seq),
      timestampMs: Int64(
        _base.subtract(Duration(minutes: minutesAgo)).millisecondsSinceEpoch,
      ),
      askPerson: AskPerson(
        id: 'q$seq',
        title: 'Question $seq',
        revision: revision,
        wantsText: text,
      ),
    );

void main() {
  late RecordingBackend backend;
  late DateTime now;

  Future<FocusSession> start(Workspace workspace) async {
    backend.workspace.apply(workspace);
    final session = FocusSession(
      backend,
      entries: NeedsYouEntries.of(backend),
      now: () => now,
    );
    addTearDown(session.dispose);
    await pumpEventQueue();
    return session;
  }

  List<String> keys(FocusSession session) => [
    for (final item in session.items) item.key,
  ];

  setUp(() {
    backend = RecordingBackend();
    now = _base;
    backend.entriesById
      ..['june/1'] = _ask(1, 30)
      ..['june/2'] = _ask(2, 60)
      ..['mista/7'] = _ask(7, 5);
  });

  test('what stops agents first, then the newest', () async {
    final session = await start(
      _waiting(june: [1, 2], mista: [7], devices: ['d1']),
    );
    // Mista's 5 min ago, June's 30 and 60.
    expect(keys(session), [
      'device:d1',
      'agent:mista/7',
      'agent:june/1',
      'agent:june/2',
    ]);
    expect(session.current?.key, 'device:d1');
    expect(session.position, (1, 4));
  });

  for (final (from, seq) in [
    ('another agent', 'mista'),
    ('the same agent', 'june'),
  ]) {
    for (final how in [
      'moving on',
      'answering',
      'pressing its buttons',
      'picking it',
    ]) {
      test('on card 7 of 8 (reached by $how), a new card from $from joins '
          'the queue and the card shown stays', () async {
        for (var i = 1; i <= 4; i++) {
          backend.entriesById['june/$i'] = _ask(i, 100 - i * 10);
          backend.entriesById['mista/${i + 10}'] = _ask(i + 10, 95 - i * 10);
        }
        final juneSeqs = [1, 2, 3, 4];
        final mistaSeqs = [11, 12, 13, 14];
        final session = await start(_waiting(june: juneSeqs, mista: mistaSeqs));
        expect(session.items, hasLength(8));
        final order = keys(session);
        switch (how) {
          case 'moving on':
            for (var i = 0; i < 6; i++) {
              session.next();
            }
          case 'picking it':
            session.select(order[6]);
          default:
            // The first six answered here, one after the other.
            final june = [...juneSeqs];
            final mista = [...mistaSeqs];
            for (final key in order.take(6)) {
              how == 'answering' ? session.sending(key) : session.touched(key);
              final seq = int.parse(key.split('/').last);
              june.remove(seq);
              mista.remove(seq);
              backend.workspace.apply(_waiting(june: june, mista: mista));
              await pumpEventQueue();
            }
            juneSeqs
              ..clear()
              ..addAll(june);
            mistaSeqs
              ..clear()
              ..addAll(mista);
        }
        final shown = session.current?.key;
        expect(shown, order[6]);
        final newSeq = seq == 'mista' ? 20 : 9;
        backend.entriesById['$seq/$newSeq'] = _ask(newSeq, 0);
        backend.workspace.apply(
          _waiting(
            june: [...juneSeqs, if (seq == 'june') newSeq],
            mista: [...mistaSeqs, if (seq == 'mista') newSeq],
          ),
        );
        await pumpEventQueue();
        expect(session.current?.key, shown);
        expect(keys(session), contains('agent:$seq/$newSeq'));
      });
    }
  }

  for (final how in ['pressing its buttons', 'answering']) {
    test('on card 7 of 8 (reached by $how), card 8 changed by its agent '
        'rises in the queue, and the card shown stays', () async {
      for (var i = 1; i <= 8; i++) {
        backend.entriesById['june/$i'] = _ask(i, 100 - i * 10);
      }
      final waiting = [for (var i = 1; i <= 8; i++) i];
      final session = await start(_waiting(june: waiting));
      final order = keys(session);
      for (final key in order.take(6)) {
        how == 'answering' ? session.sending(key) : session.touched(key);
        waiting.remove(int.parse(key.split('/').last));
        backend.workspace.apply(_waiting(june: waiting));
        await pumpEventQueue();
      }
      final shown = session.current!;
      expect(shown.key, order[6]);
      expect(session.position, (1, 2));
      final last = session.items.last;
      backend.entriesById['june/${last.seq}'] = _ask(last.seq, 80)
        ..askPerson.updatedMs = Int64(_base.millisecondsSinceEpoch);
      NeedsYouEntries.of(backend).fetch(last);
      await pumpEventQueue();
      backend.workspace.apply(_waiting(june: waiting));
      await pumpEventQueue();
      if (how == 'pressing its buttons') {
        // Nothing moved by a key or the queue: the order still follows
        // the cards' times.
        expect(keys(session).first, last.key, reason: 'risen to the top');
      }
      expect(session.current?.key, shown.key);
    });
  }

  test('on the first card, untouched, while the order still settles (a '
      "card's time not in yet): one coming in and one rising leave the card "
      'shown where it is', () async {
    backend.entriesById
      ..remove('june/1')
      ..['june/2'] = _ask(2, 60)
      ..['june/3'] = _ask(3, 50);
    final session = await start(_waiting(june: [1, 2, 3]));
    final shown = session.current!;
    expect(shown.key, 'agent:june/3');
    // Read past the sitting's first moment.
    now = now.add(focusSettleFor);
    // Its time comes, the newest: it goes to the top.
    backend.entriesById['june/1'] = _ask(1, 1);
    NeedsYouEntries.of(backend)
        .fetch(session.items.firstWhere((item) => item.key == 'agent:june/1'));
    await pumpEventQueue();
    // A new one comes in.
    backend.entriesById['june/9'] = _ask(9, 0);
    backend.workspace.apply(_waiting(june: [1, 2, 3, 9]));
    await pumpEventQueue();
    expect(keys(session).take(2), ['agent:june/9', 'agent:june/1']);
    expect(session.current?.key, shown.key);
  });

  test('scrolled in the sitting\'s first moment, the card shown stays as '
      'the order settles round it', () async {
    backend.entriesById.remove('june/1');
    final session = await start(_waiting(june: [1, 2]));
    final shown = session.current!;
    expect(shown.key, 'agent:june/2');
    session.reading();
    backend.entriesById['june/1'] = _ask(1, 1);
    NeedsYouEntries.of(backend)
        .fetch(session.items.firstWhere((item) => item.key == 'agent:june/1'));
    await pumpEventQueue();
    expect(keys(session).first, 'agent:june/1');
    expect(session.current?.key, shown.key);
  });

  test('on the first card, untouched, another changed by its agent rises '
      'in the queue, and the card shown stays', () async {
    for (var i = 1; i <= 3; i++) {
      backend.entriesById['june/$i'] = _ask(i, 100 - i * 10);
    }
    final session = await start(_waiting(june: [1, 2, 3]));
    final shown = session.current!;
    expect(shown.key, 'agent:june/3');
    now = now.add(focusSettleFor);
    backend.entriesById['june/1'] = _ask(1, 90)
      ..askPerson.updatedMs = Int64(_base.millisecondsSinceEpoch);
    NeedsYouEntries.of(backend).fetch(session.items.last);
    await pumpEventQueue();
    backend.workspace.apply(_waiting(june: [1, 2, 3]));
    await pumpEventQueue();
    expect(keys(session).first, 'agent:june/1', reason: 'risen to the top');
    expect(session.current?.key, shown.key);
  });

  test('J and K go through what waits, round', () async {
    final session = await start(_waiting(june: [1, 2], mista: [7]));
    expect(session.current?.key, 'agent:mista/7');
    session.next();
    expect(session.current?.key, 'agent:june/1');
    session.previous();
    session.previous();
    expect(session.current?.key, 'agent:june/2');
  });

  test('a Replied row looked at stays on the stage while its agent works on '
      'it, leaves the sitting once the person moves on, and joins it if its '
      'agent answers meanwhile', () async {
    Workspace replied({List<int> mista = const []}) {
      final workspace = _waiting(june: [1], mista: mista);
      if (mista.isEmpty) workspace.agents.last.repliedSeqs.add(Int64(7));
      return workspace;
    }

    final session = await start(replied());
    expect(keys(session), ['agent:june/1']);
    final item = session.replied.single;
    session.showReplied(item);
    expect(session.current?.key, 'agent:mista/7');
    expect(session.footOf(item), "Waiting for Mista's answer.");
    backend.workspace.apply(
      replied()..agents.last.status = AgentStatus.AGENT_STATUS_WORKING,
    );
    await pumpEventQueue();
    expect(session.current?.key, 'agent:mista/7');
    expect(session.footOf(item), 'Mista is answering…');
    session.next();
    expect(session.current?.key, 'agent:june/1');
    expect(keys(session), ['agent:june/1']);

    // Looked at again, and answered on while it shows: it waits, in the
    // sitting, and stays once the person moves on.
    session.showReplied(item);
    backend.workspace.apply(replied(mista: [7]));
    await pumpEventQueue();
    expect(session.footOf(item), isNull);
    session.next();
    expect(keys(session), containsAll(['agent:june/1', 'agent:mista/7']));
  });

  test('back from Replied with its agent\'s answer, it rises to the top of '
      'what waits, marked until opened', () async {
    final session = await start(
      _waiting(june: [1, 2])..agents.last.repliedSeqs.add(Int64(7)),
    );
    session.next();
    expect(keys(session), ['agent:june/1', 'agent:june/2']);
    backend.entriesById['mista/7'] = _ask(7, 500);
    backend.workspace.apply(_waiting(june: [1, 2], mista: [7]));
    await pumpEventQueue();
    expect(keys(session).first, 'agent:mista/7');
    expect(session.answeredBack('agent:mista/7'), isTrue);
    session.select('agent:mista/7');
    expect(session.answeredBack('agent:mista/7'), isFalse);
  });

  test("its agent's answer after a reply is new until the person moves "
      'on', () async {
    final session = await start(
      _waiting(june: [1, 2])..agents.last.repliedSeqs.add(Int64(7)),
    );
    expect(session.answerIsNew('agent:mista/7'), isFalse);
    backend.entriesById['mista/7'] = _ask(7, 500);
    backend.workspace.apply(_waiting(june: [1, 2], mista: [7]));
    await pumpEventQueue();
    expect(session.answerIsNew('agent:mista/7'), isTrue);
    expect(session.answerIsNew('agent:june/1'), isFalse);
    session.select('agent:mista/7');
    expect(session.answerIsNew('agent:mista/7'), isTrue);
    session.next();
    expect(session.answerIsNew('agent:mista/7'), isFalse);
  });

  test("History's header says how a record ended: decided, or what "
      'happened when no one chose', () {
    NeedsYouRecord join(ServerJoinEnded ended, NeedsYouOutcome outcome) =>
        NeedsYouRecord(
          kind: NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_SERVER_JOIN,
          outcome: outcome,
          serverJoin: ServerJoinRecord(ended: ended),
        );
    String when(NeedsYouRecord record) => focusHistoryWhen(record, '2h ago');
    expect(
      when(
        join(
          ServerJoinEnded.SERVER_JOIN_ENDED_APPROVED,
          NeedsYouOutcome.NEEDS_YOU_OUTCOME_APPROVED,
        ),
      ),
      'Decided 2h ago',
    );
    expect(
      when(
        join(
          ServerJoinEnded.SERVER_JOIN_ENDED_EXPIRED,
          NeedsYouOutcome.NEEDS_YOU_OUTCOME_UNSPECIFIED,
        ),
      ),
      'Expired 2h ago',
    );
    for (final ended in [
      ServerJoinEnded.SERVER_JOIN_ENDED_TWO_AT_ONCE,
      ServerJoinEnded.SERVER_JOIN_ENDED_STOPPED,
    ]) {
      expect(
        when(join(ended, NeedsYouOutcome.NEEDS_YOU_OUTCOME_UNSPECIFIED)),
        'Ended 2h ago',
      );
    }
    expect(
      when(
        NeedsYouRecord(
          kind: NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_QUESTION,
          outcome: NeedsYouOutcome.NEEDS_YOU_OUTCOME_WITHDRAWN,
        ),
      ),
      'Withdrawn 2h ago',
    );
    expect(
      when(
        NeedsYouRecord(kind: NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_SEALED),
      ),
      '2h ago',
    );
  });

  test('who the replies wait for, under nothing left', () {
    String? waitingFor(List<String> names) => focusWaitingFor(
      Workspace(
        agents: [
          // Two replies to the first: it's named once.
          for (final (index, name) in names.indexed)
            Agent(
              id: 'a$index',
              name: name,
              repliedSeqs: [Int64(1), if (index == 0) Int64(2)],
            ),
        ],
      ),
    );
    expect(waitingFor([]), isNull);
    expect(waitingFor(['Mista']), 'Waiting for Mista to answer.');
    expect(
      waitingFor(['Mista', 'June']),
      'Waiting for Mista and June to answer.',
    );
    expect(
      waitingFor(['Mista', 'June', 'Ana']),
      'Waiting for Mista, June and Ana to answer.',
    );
    expect(
      waitingFor(['Mista', 'June', 'Ana', 'Kai']),
      'Waiting for Mista, June and 2 others to answer.',
    );
  });

  test('answered here: how it ended, a receipt, and on to the next', () async {
    final session = await start(_waiting(june: [1, 2], mista: [7]));
    session.sending('agent:mista/7');
    expect(session.outcomeOf('agent:mista/7')?.words, 'Sending…');
    backend.workspace.apply(_waiting(june: [1, 2]));
    await pumpEventQueue();
    expect(session.outcomeOf('agent:mista/7')?.words, 'Approved');
    expect(session.receipt, 'Approved · Mista');
    expect(session.current?.key, 'agent:june/1');
    expect(session.answered, 1);
    // It keeps its place, answered, and J skips it.
    expect(keys(session).first, 'agent:mista/7');
    session.next();
    session.next();
    expect(session.current?.key, 'agent:june/1');
  });

  test(
    'dismissed here with a reason: the receipt says Dismissed, not '
    'Approved (Zucchero row 650); a no refused, then a yes, says Approved',
    () async {
      final session = await start(_waiting(june: [1, 2], mista: [7]));
      expect(session.current?.key, 'agent:mista/7');
      var refuse = true;
      session.answer.value = CardAnswer(
        key: 'agent:mista/7',
        docked: true,
        yes: 'Approve',
        no: 'Dismiss',
        onYes: () async {},
        onNo: (_) async {
          if (refuse) throw const AnswerNotSent();
        },
      );
      await session.no();
      expect(session.outcomeOf('agent:mista/7'), isNull, reason: 'refused');
      await session.yes();
      backend.workspace.apply(_waiting(june: [1, 2]));
      await pumpEventQueue();
      expect(session.receipt, 'Approved · Mista');

      refuse = false;
      session.answer.value = CardAnswer(
        key: 'agent:june/1',
        docked: true,
        yes: 'Approve',
        no: 'Dismiss',
        onYes: () async {},
        onNo: (_) async {},
      );
      expect(session.current?.key, 'agent:june/1');
      await session.no();
      backend.workspace.apply(_waiting(june: [2]));
      await pumpEventQueue();
      expect(session.outcomeOf('agent:june/1')?.words, 'Dismissed');
      expect(session.receipt, 'Dismissed · June');
    },
  );

  test("resolved here: the receipt says Resolved, not Approved", () async {
    final session = await start(_waiting(june: [1, 2], mista: [7]));
    expect(session.current?.key, 'agent:mista/7');
    session.answer.value = CardAnswer(
      key: 'agent:mista/7',
      docked: true,
      yes: 'Approve',
      no: 'Dismiss',
      onYes: () async {},
      onNo: (_) async {},
      onResolve: () async {},
    );
    await session.resolve();
    backend.workspace.apply(_waiting(june: [1, 2]));
    await pumpEventQueue();
    expect(session.outcomeOf('agent:mista/7')?.words, 'Resolved');
    expect(session.receipt, 'Resolved · Mista');
  });

  test("answered by the card's own button: once the card comes back "
      'answered, the receipt says how, in its words', () async {
    final session = await start(_waiting(june: [1, 2], mista: [7]));
    session.touched('agent:mista/7');
    // The card as the backend now has it: dismissed. What the session held
    // read as it was before.
    backend.entriesById['mista/7'] = _ask(7, 5)
      ..askPerson.state = AskPersonState.ASK_PERSON_STATE_DISMISSED;
    backend.workspace.apply(_waiting(june: [1, 2]));
    await pumpEventQueue();
    expect(session.outcomeOf('agent:mista/7')?.words, 'Dismissed');
    expect(session.receipt, 'Dismissed · Mista');
  });

  test(
    "an errand's or a secret's card ends in its own words: Paid, "
    "Couldn't pay, Gave Hetzner, a login's no Dismissed, Allowed once",
    () async {
      Entry payment(int seq, int minutesAgo) => _ask(seq, minutesAgo)
        ..askPerson.handoff = ErrandHandoff(
          kind: ErrandHandoffKind.ERRAND_HANDOFF_KIND_PAYMENT,
          domain: 'example.com',
        );
      Entry secret(int seq, SecretRequest request) => Entry(
        seq: Int64(seq),
        timestampMs: Int64(_base.millisecondsSinceEpoch),
        secretRequest: request,
      );
      backend.entriesById
        ..['june/1'] = payment(1, 30)
        ..['june/2'] = payment(2, 60)
        ..['mista/7'] = secret(
          7,
          SecretRequest(
            id: 'r7',
            state: SecretRequestState.SECRET_REQUEST_STATE_GRANTED,
            secretName: 'Hetzner',
          ),
        )
        ..['mista/8'] = secret(
          8,
          SecretRequest(
            id: 'r8',
            state: SecretRequestState.SECRET_REQUEST_STATE_PENDING,
            login: true,
            loginSite: 'x.com',
          ),
        )
        ..['mista/9'] = Entry(
          seq: Int64(9),
          timestampMs: Int64(_base.millisecondsSinceEpoch),
          secretApproval: SecretApproval(
            id: 'a9',
            state: SecretApprovalState.SECRET_APPROVAL_STATE_ALLOWED,
          ),
        );
      final session = await start(_waiting(june: [1, 2], mista: [7, 8, 9]));
      Future<void> no(String key) async {
        while (session.current?.key != key) {
          session.next();
        }
        session.answer.value = CardAnswer(
          key: key,
          docked: true,
          yes: 'Yes',
          no: 'No',
          onYes: () async {},
          onNo: (_) async {},
        );
        await session.no();
      }

      session.sending('agent:june/1');
      session.sending('agent:mista/7');
      session.sending('agent:mista/9');
      await no('agent:june/2');
      await no('agent:mista/8');
      backend.workspace.apply(_waiting());
      await pumpEventQueue();
      expect(session.outcomeOf('agent:june/1')?.words, 'Paid');
      expect(session.outcomeOf('agent:june/2')?.words, "Couldn't pay");
      expect(session.outcomeOf('agent:mista/7')?.words, 'Gave Hetzner');
      expect(session.outcomeOf('agent:mista/8')?.words, 'Dismissed');
      expect(session.outcomeOf('agent:mista/9')?.words, 'Allowed once');
    },
  );

  test('answered elsewhere: it stays, saying so', () async {
    final session = await start(_waiting(june: [1, 2], mista: [7]));
    backend.workspace.apply(_waiting(june: [1, 2]));
    await pumpEventQueue();
    expect(session.current?.key, 'agent:mista/7');
    expect(
      session.outcomeOf('agent:mista/7')?.words,
      'Answered on another device',
    );
    expect(session.answered, 0);
    // The card says which device, once it comes again (§9.2).
    backend.entriesById['mista/7'] = _ask(7, 5)
      ..answeredOn = AnsweredOn(deviceId: 'd9', deviceName: "Matt's iPhone");
    NeedsYouEntries.of(backend).fetch(session.current!);
    await pumpEventQueue();
    expect(
      session.outcomeOf('agent:mista/7')?.words,
      "Answered on Matt's iPhone",
    );
  });

  for (final moved in [false, true]) {
    test(
      'a code from Claktory\'s browser answered here: the errand\'s next '
      'hand-off (another code) takes the stage in place of the card moved '
      'on to${moved ? ', unless the person touched that card since' : ''}',
      () async {
        Entry handoff(int seq) => _ask(seq, 1)
          ..askPerson.handoff = ErrandHandoff(
            errandId: 'e1',
            kind: ErrandHandoffKind.ERRAND_HANDOFF_KIND_CODE,
            seq: Int64(seq),
          )
          ..askPerson.code = true;
        backend.entriesById['mista/7'] = handoff(7);
        final session = await start(_waiting(june: [1, 2], mista: [7]));
        expect(session.current?.key, 'agent:mista/7');
        session.touched('agent:mista/7');
        await backend.answerAsk('mista', 7, text: '123456');
        backend.workspace.apply(_waiting(june: [1, 2]));
        await pumpEventQueue();
        expect(session.current?.key, 'agent:june/1');
        if (moved) session.touched('agent:june/1');
        // The site asks for another code.
        backend.entriesById['mista/8'] = handoff(8);
        backend.workspace.apply(_waiting(june: [1, 2], mista: [8]));
        await pumpEventQueue();
        expect(session.current?.key, moved ? 'agent:june/1' : 'agent:mista/8');
      },
    );
  }

  for (final heldFirst in [true, false]) {
    test('answered from its conversation\'s card on this device, held: it '
        'ended here, with Undo (${heldFirst ? 'the hold said first' : 'the '
                  'card stopping first'})', () async {
      final session = await start(_waiting(june: [1, 2], mista: [7]));
      expect(session.current?.key, 'agent:mista/7');
      void stop() => backend.workspace.apply(
        _waiting(june: [1, 2], mista: [7])
          ..heldAnswers.add(
            HeldAnswer(
              id: 'h1',
              request: 'AnswerAsk',
              agentId: 'mista',
              seq: Int64(7),
            ),
          ),
      );
      backend.heldAs = (message) => message.hasAnswerAsk()
          ? AnswerHeld(
              id: 'h1',
              deliverAtMs: Int64(
                DateTime.now()
                    .add(const Duration(seconds: 6))
                    .millisecondsSinceEpoch,
              ),
            )
          : null;
      // The card stopping is heard as the answer goes, before its reply.
      if (!heldFirst) backend.onSend = (_) => stop();
      await backend.answerAsk('mista', 7);
      if (heldFirst) stop();
      await pumpEventQueue();
      expect(session.outcomeOf('agent:mista/7')?.words, 'Approved');
      expect(session.outcomeOf('agent:mista/7')?.here, isTrue);
      expect(session.receiptUndoes, isTrue);
      expect(session.answered, 1);
      expect(session.current?.key, 'agent:june/1');
    });
  }

  test('on or off is the backend\'s, by device (§9.1)', () async {
    backend.workspace.apply(_waiting(june: [1]));
    expect(focusModeOf(backend).value, isFalse);
    setFocusMode(backend, true);
    expect(focusModeOf(backend).value, isTrue, reason: 'at once');
    expect(backend.sent.last.setFocusMode.on, isTrue);
    // Said back for this computer's app; another device's is its own.
    backend.workspace.apply(
      _waiting(june: [1])..settings = Settings(focusMode: ['local']),
    );
    expect(focusModeOf(backend).value, isTrue);
    backend.workspace.apply(
      _waiting(june: [1])..settings = Settings(focusMode: ['d9']),
    );
    expect(focusModeOf(backend).value, isFalse);
  });

  test('every run starts out of focus mode (#599, Squalo\'s F1): a device '
      'still listed when the app first hears from its Claktory (quit in '
      'focus mode) is taken out, and never shown in it', () async {
    expect(focusModeOf(backend).value, isFalse);
    backend.workspace.apply(
      _waiting(june: [1])..settings = Settings(focusMode: ['local']),
    );
    expect(focusModeOf(backend).value, isFalse);
    expect(backend.sent.last.setFocusMode.on, isFalse);
    // Its echo, then on again in this run: kept, through what comes after.
    backend.workspace.apply(_waiting(june: [1]));
    setFocusMode(backend, true);
    backend.workspace.apply(
      _waiting(june: [1])..settings = Settings(focusMode: ['local']),
    );
    expect(focusModeOf(backend).value, isTrue);
    expect(
      backend.sent
          .where((m) => m.hasSetFocusMode())
          .map((m) => m.setFocusMode.on),
      [false, true],
    );
  });

  test('another Claktory opened in focus mode from the queue before this '
      'run heard from it stays in it (Polnareff 48256)', () async {
    setFocusMode(backend, true);
    backend.workspace.apply(
      _waiting(june: [1])..settings = Settings(focusMode: ['local']),
    );
    expect(focusModeOf(backend).value, isTrue);
    expect(
      backend.sent
          .where((m) => m.hasSetFocusMode())
          .map((m) => m.setFocusMode.on),
      [true],
    );
  });

  test('a card asked for (a notification tapped) comes up once it has '
      'come', () async {
    backend.needsYouCard.value = 'agent:june/2';
    final session = await start(_waiting(june: [1]));
    expect(session.current?.key, 'agent:june/1');
    expect(backend.needsYouCard.value, 'agent:june/2', reason: 'kept');
    backend.workspace.apply(_waiting(june: [1, 2]));
    await pumpEventQueue();
    expect(session.current?.key, 'agent:june/2');
    expect(backend.needsYouCard.value, isNull);
    // The order still settles around it: Mista's older card comes in
    // first, and June's stays showing.
    backend.workspace.apply(_waiting(june: [1, 2], mista: [7]));
    await pumpEventQueue();
    expect(session.current?.key, 'agent:june/2');
    expect(keys(session).first, 'agent:mista/7');
    expect(session.position, (3, 3));
  });

  test('a new card goes in at the top of its kind, as the newest; it never '
      'takes the stage, nor while the order still settles', () async {
    final session = await start(_waiting(june: [1], mista: [7]));
    expect(session.current?.key, 'agent:mista/7');
    backend.entriesById['june/3'] = _ask(3, 1);
    backend.workspace.apply(_waiting(june: [1, 3], mista: [7]));
    await pumpEventQueue();
    expect(keys(session), ['agent:june/3', 'agent:mista/7', 'agent:june/1']);
    expect(session.current?.key, 'agent:mista/7', reason: 'not settled yet');
    session.next();
    expect(session.current?.key, 'agent:june/1');
    backend.workspace.apply(
      _waiting(june: [1, 3], mista: [7], devices: ['d1']),
    );
    await pumpEventQueue();
    expect(keys(session), [
      'device:d1',
      'agent:june/3',
      'agent:mista/7',
      'agent:june/1',
    ]);
    // The card showing stays.
    expect(session.current?.key, 'agent:june/1');
  });

  test('answered, the next is the row below; past the last, the top again '
      'if anything newer waits', () async {
    final session = await start(_waiting(june: [1, 2], mista: [7]));
    session.select('agent:june/1');
    session.sending('agent:june/1');
    backend.workspace.apply(_waiting(june: [2], mista: [7]));
    await pumpEventQueue();
    expect(session.current?.key, 'agent:june/2', reason: 'the older one');
    session.sending('agent:june/2');
    backend.workspace.apply(_waiting(mista: [7]));
    await pumpEventQueue();
    expect(session.current?.key, 'agent:mista/7', reason: 'round to the top');
  });

  test('changed by its agent: no yes or no for a second', () async {
    final session = await start(_waiting(mista: [7]));
    expect(session.guarded, isFalse);
    backend.entriesById['mista/7'] = _ask(7, 5, revision: 2);
    // Fetched again as the workspace comes (a patch from the change).
    NeedsYouEntries.of(backend).fetch(session.current!);
    await pumpEventQueue();
    expect(session.guarded, isTrue);
    now = now.add(const Duration(milliseconds: 1100));
    expect(session.guarded, isFalse);
  });

  test('an alert marked read here says Read, as History does; read '
      'elsewhere, on another device', () async {
    Workspace withAlert(String id) => _waiting(june: [1])
      ..alerts.add(
        Alert(
          id: id,
          agentId: 'june',
          title: 'The build broke',
          sentMs: Int64(_base.millisecondsSinceEpoch),
        ),
      );
    final session = await start(withAlert('a1'));
    final here = keys(session).firstWhere((key) => key.contains('a1'));
    session.sending(here);
    backend.workspace.apply(_waiting(june: [1]));
    await pumpEventQueue();
    expect(session.outcomeOf(here)?.words, 'Read');
    backend.workspace.apply(withAlert('a2'));
    await pumpEventQueue();
    final elsewhere = keys(session).firstWhere((key) => key.contains('a2'));
    backend.workspace.apply(_waiting(june: [1]));
    await pumpEventQueue();
    expect(session.outcomeOf(elsewhere)?.words, 'Read on another device');
  });

  test('replied on and waiting again: it waits where it was', () async {
    final session = await start(_waiting(june: [1, 2], mista: [7]));
    session.sending('agent:mista/7');
    backend.workspace.apply(_waiting(june: [1, 2]));
    await pumpEventQueue();
    backend.workspace.apply(_waiting(june: [1, 2], mista: [7]));
    await pumpEventQueue();
    expect(session.outcomeOf('agent:mista/7'), isNull);
    expect(keys(session).first, 'agent:mista/7');
    expect(session.position, (2, 3));
  });

  group('on a Mac', () {
    Future<Harness> show(WidgetTester tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final harness = Harness(
        _waiting(june: [1, 2], mista: [7])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1',
      );
      harness.backend.entriesById
        ..['june/1'] = _ask(1, 30)
        ..['june/2'] = _ask(2, 60)
        ..['mista/7'] = _ask(7, 5);
      await harness.show(tester);
      await settle(tester);
      return harness;
    }

    Future<void> focusKey(WidgetTester tester) async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyN);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
    }

    // The card on the stage (the queue's rows say what they ask too).
    Finder onStage(String text) =>
        find.descendant(of: find.byType(FocusStage), matching: find.text(text));

    for (final from in ['mista', 'june']) {
      testWidgets(
        'on card 7 of 8, a new card from ${from == 'june' ? 'the same agent' : 'another agent'} joins the queue; the stage keeps its card',
        (tester) async {
          tester.view.physicalSize = const Size(1440, 900);
          tester.view.devicePixelRatio = 1;
          addTearDown(tester.view.reset);
          final june = [1, 2, 3, 4];
          final mista = [11, 12, 13, 14];
          final harness = Harness(_waiting(june: june, mista: mista));
          for (final seq in [...june, ...mista]) {
            harness.backend.entriesById['${seq > 10 ? 'mista' : 'june'}/$seq'] =
                _ask(seq, 100 - seq * 3);
          }
          await harness.show(tester);
          await settle(tester);
          await focusKey(tester);
          final session = focusSessionOf(harness.backend)!;
          for (var i = 0; i < 6; i++) {
            await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
            await settle(tester);
          }
          final shown = session.current!;
          expect(session.position, (7, 8));
          final title = 'Question ${shown.seq}';
          expect(onStage(title), findsOneWidget);
          final seq = from == 'june' ? 9 : 20;
          harness.backend.entriesById['$from/$seq'] = _ask(seq, 0);
          harness.backend.workspace.apply(
            _waiting(
              june: [...june, if (from == 'june') seq],
              mista: [...mista, if (from == 'mista') seq],
            ),
          );
          await settle(tester);
          await tester.pump(const Duration(seconds: 2));
          await settle(tester);
          expect(session.current?.key, shown.key);
          expect(onStage(title), findsOneWidget);
          expect(session.items, hasLength(9));
        },
      );
    }

    testWidgets("a pipe's own item: the stage's head is the pipe's, its "
        'portal and the other side beside its name', (tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final harness = Harness(
        _waiting()
          ..projects.add(Project(id: 'p1', name: 'Studio'))
          ..pipes.add(
            Pipe(
              id: 'pipe1',
              name: 'Card One',
              projectId: 'p1',
              state: PipeState.PIPE_STATE_APPROVAL,
              peer: PipePeer(claktoryName: 'Blue Lab QA'),
            ),
          ),
      );
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      final header = find.byWidgetPredicate(
        (widget) => widget.runtimeType.toString() == '_StageHeader',
      );
      expect(
        find.descendant(
          of: header,
          matching: find.byWidgetPredicate(
            (widget) =>
                widget is NameRoleLine &&
                widget.name == 'Card One' &&
                widget.role == 'Blue Lab QA',
          ),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(of: header, matching: find.byType(PortalGlyph)),
        findsOneWidget,
      );
    });

    testWidgets("a step's field and row are the dock's: Can't do this and "
        'Done, the words going with either and Return replying; ⌘↩ is '
        'Done', (tester) async {
      final harness = await show(tester);
      harness.backend.entriesById['mista/7'] = _ask(7, 5)
        ..askPerson.steps.addAll([
          AskStep(
            text: 'Open System Settings',
            state: AskStepState.ASK_STEP_STATE_DONE,
          ),
          AskStep(text: 'Choose Login Items'),
        ]);
      await focusKey(tester);
      final dock = find.byKey(const ValueKey('focus-dock'));
      Finder inDock(String text) =>
          find.descendant(of: dock, matching: find.text(text));
      expect(onStage('Choose Login Items'), findsOneWidget);
      expect(inDock('Done'), findsOneWidget);
      expect(inDock("Can't do this"), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.byType(EditableText),
        ),
        findsOneWidget,
        reason: "the dock's field only",
      );
      await tester.enterText(
        find.descendant(of: dock, matching: find.byType(EditableText)),
        'Found it under General',
      );
      await settle(tester);
      expect(
        inDock(
          "Your words go with Done or Can't do this. ↩ replies and leaves "
          'the step open.',
        ),
        findsOneWidget,
      );
      expect(inDock('Submit'), findsNothing);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      final done = harness.backend.sent
          .lastWhere((m) => m.hasAnswerAsk())
          .answerAsk;
      expect((done.seq.toInt(), done.step, done.dismiss), (7, 1, false));
      expect(done.text, 'Found it under General');
    });

    for (final held in [true, false]) {
      testWidgets('a procedure stays on the stage through its steps, each Done '
          'showing the next, and moves on only after the last '
          '(${held ? 'each Done held for Undo' : 'each Done going at once'})', (
        tester,
      ) async {
        final harness = await show(tester);
        final backend = harness.backend;
        const texts = [
          'Open the Play Console',
          'Make the app',
          'Upload the bundle',
        ];
        Entry at(int done) => _ask(7, 5)
          ..askPerson.steps.addAll([
            for (var i = 0; i < texts.length; i++)
              AskStep(
                text: texts[i],
                state: i < done
                    ? AskStepState.ASK_STEP_STATE_DONE
                    : AskStepState.ASK_STEP_STATE_PENDING,
              ),
          ]);
        Workspace now({bool mista = true, bool listed = false}) =>
            _waiting(june: [1, 2], mista: [if (mista) 7])
              ..projects.add(Project(id: 'p1', name: 'Factory'))
              ..agents.first.projectId = 'p1'
              ..heldAnswers.addAll([
                if (listed)
                  HeldAnswer(
                    id: 'h1',
                    request: 'AnswerAsk',
                    agentId: 'mista',
                    seq: Int64(7),
                  ),
              ]);
        backend.entriesById['mista/7'] = at(0);
        await focusKey(tester);
        final session = focusSessionOf(backend)!;
        expect(session.current?.key, 'agent:mista/7');
        expect(onStage(texts[0]), findsOneWidget);
        if (held) {
          backend.heldAs = (message) => message.hasAnswerAsk()
              ? AnswerHeld(
                  id: 'h1',
                  deliverAtMs: Int64(
                    DateTime.now()
                        .add(const Duration(seconds: 6))
                        .millisecondsSinceEpoch,
                  ),
                )
              : null;
          backend.onSend = (message) {
            if (message.hasAnswerAsk()) {
              backend.workspace.apply(now(mista: false, listed: true));
            }
          };
        }
        final dock = find.byKey(const ValueKey('focus-dock'));
        for (var done = 0; done < texts.length; done++) {
          await tester.pump(focusChangeGuard);
          await tester.tap(
            find.descendant(of: dock, matching: find.text('Done')),
          );
          await settle(tester);
          final answer = backend.sent
              .lastWhere((m) => m.hasAnswerAsk())
              .answerAsk;
          expect(
            backend.sent.where((m) => m.hasAnswerAsk()).length,
            done + 1,
            reason: 'Done on step ${done + 1} sent',
          );
          expect(answer.step, done);
          if (done == texts.length - 1) break;
          expect(
            session.current?.key,
            'agent:mista/7',
            reason: 'still on its card after step ${done + 1}',
          );
          // The answer goes: the card is back, at its next step.
          backend.entriesById['mista/7'] = at(done + 1);
          backend.workspace.apply(now());
          NeedsYouEntries.of(backend).fetch(session.current!);
          await settle(tester);
          expect(session.current?.key, 'agent:mista/7');
          expect(onStage(texts[done + 1]), findsOneWidget);
        }
        // The last step done: the card is finished, and the stage moves on.
        backend.onSend = null;
        backend.entriesById['mista/7'] = at(texts.length)
          ..askPerson.state = AskPersonState.ASK_PERSON_STATE_ANSWERED;
        backend.workspace.apply(now(mista: false));
        await settle(tester);
        expect(session.current?.key, isNot('agent:mista/7'));
        // The last hold runs out.
        await tester.pump(const Duration(seconds: 7));
      });
    }

    for (final held in [true, false]) {
      testWidgets("Can't do this on a step keeps the card on the stage, its "
          "row reading which step couldn't be done, through its delivery, "
          'until the person moves on '
          '(${held ? 'held for Undo' : 'going at once'})', (tester) async {
        final harness = await show(tester);
        final backend = harness.backend;
        Entry stoppedAt(AskStepState second) =>
            _ask(7, 5)
              ..askPerson.steps.addAll([
                AskStep(
                  text: 'Open the Play Console',
                  state: AskStepState.ASK_STEP_STATE_DONE,
                ),
                AskStep(text: 'Make the app', state: second),
                AskStep(text: 'Upload the bundle'),
              ]);
        Workspace without({bool listed = false}) => _waiting(june: [1, 2])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1'
          ..heldAnswers.addAll([
            if (listed)
              HeldAnswer(
                id: 'h1',
                request: 'AnswerAsk',
                agentId: 'mista',
                seq: Int64(7),
              ),
          ]);
        backend.entriesById['mista/7'] = stoppedAt(
          AskStepState.ASK_STEP_STATE_PENDING,
        );
        await focusKey(tester);
        final session = focusSessionOf(backend)!;
        expect(session.current?.key, 'agent:mista/7');
        if (held) {
          backend.heldAs = (message) => message.hasAnswerAsk()
              ? AnswerHeld(
                  id: 'h1',
                  deliverAtMs: Int64(
                    DateTime.now()
                        .add(const Duration(seconds: 6))
                        .millisecondsSinceEpoch,
                  ),
                )
              : null;
          backend.onSend = (message) {
            if (message.hasAnswerAsk()) {
              backend.workspace.apply(without(listed: true));
            }
          };
        }
        final dock = find.byKey(const ValueKey('focus-dock'));
        await tester.enterText(
          find.descendant(of: dock, matching: find.byType(EditableText)),
          'No Make app button',
        );
        await tester.pump(focusChangeGuard);
        await tester.tap(
          find.descendant(of: dock, matching: find.text("Can't do this")),
        );
        await settle(tester);
        final stopped = backend.sent
            .lastWhere((m) => m.hasAnswerAsk())
            .answerAsk;
        expect((stopped.step, stopped.dismiss), (1, true));
        // Stopped there, it waits for Mista, out of what waits for the
        // person.
        backend.onSend = null;
        backend.workspace.apply(without(listed: held));
        await settle(tester);
        expect(session.current?.key, 'agent:mista/7');
        expect(session.outcomeOf('agent:mista/7')?.words, "Couldn't do step 2");
        // Delivered: the card closed at the step, for Mista to fix.
        backend.entriesById['mista/7'] = stoppedAt(
          AskStepState.ASK_STEP_STATE_CANT,
        )..askPerson.state = AskPersonState.ASK_PERSON_STATE_DISMISSED;
        NeedsYouEntries.of(backend).fetch(session.itemOf('agent:mista/7')!);
        backend.workspace.apply(without());
        await settle(tester);
        await tester.pump(const Duration(seconds: 7));
        await settle(tester);
        expect(session.current?.key, 'agent:mista/7');
        expect(session.outcomeOf('agent:mista/7')?.words, "Couldn't do step 2");
        await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
        await settle(tester);
        expect(session.current?.key, isNot('agent:mista/7'));
      });
    }

    group('a procedure still being worked on stays on the stage', () {
      Entry procedure(
        List<AskStepState> states, {
        List<String> texts = const [
          'Open the Play Console',
          'Make the app',
          'Upload the bundle',
        ],
        int revision = 0,
      }) => _ask(7, 5, revision: revision)
        ..askPerson.steps.addAll([
          for (var i = 0; i < texts.length; i++)
            AskStep(text: texts[i], state: states[i]),
        ]);
      const done = AskStepState.ASK_STEP_STATE_DONE;
      const pending = AskStepState.ASK_STEP_STATE_PENDING;
      Workspace workspace({
        bool mista = true,
        bool listed = false,
        int v = 0,
      }) => _waiting(june: [1, 2], mista: [if (mista) 7])
        ..projects.add(Project(id: 'p1', name: 'Factory'))
        ..agents.first.projectId = 'p1'
        ..agents.last.waitingVersions.addAll({if (v > 0) Int64(7): Int64(v)})
        ..heldAnswers.addAll([
          if (listed)
            HeldAnswer(
              id: 'h1',
              request: 'AnswerAsk',
              agentId: 'mista',
              seq: Int64(7),
            ),
        ]);
      final dock = find.byKey(const ValueKey('focus-dock'));
      Finder inDock(String text) =>
          find.descendant(of: dock, matching: find.text(text));

      /// Answers to step answers are held for Undo, as Claktory does by
      /// default: the card hides with its hold listed until it goes.
      void holding(RecordingBackend backend) {
        backend.heldAs = (message) => message.hasAnswerAsk()
            ? AnswerHeld(
                id: 'h1',
                deliverAtMs: Int64(
                  DateTime.now()
                      .add(const Duration(seconds: 6))
                      .millisecondsSinceEpoch,
                ),
              )
            : null;
        backend.onSend = (message) {
          if (message.hasAnswerAsk() && !message.answerAsk.reply) {
            backend.workspace.apply(workspace(mista: false, listed: true));
          }
        };
      }

      /// The held answer goes: the card waits again as [entry].
      Future<void> delivered(
        WidgetTester tester,
        RecordingBackend backend,
        FocusSession session,
        Entry entry, {
        int v = 0,
      }) async {
        backend.entriesById['mista/7'] = entry;
        backend.workspace.apply(workspace(v: v));
        NeedsYouEntries.of(backend).fetch(session.itemOf('agent:mista/7')!);
        await settle(tester);
      }

      testWidgets("a step's Done with a comment shows the next step", (
        tester,
      ) async {
        final harness = await show(tester);
        final backend = harness.backend;
        backend.entriesById['mista/7'] = procedure([pending, pending, pending]);
        await focusKey(tester);
        final session = focusSessionOf(backend)!;
        holding(backend);
        await tester.enterText(
          find.descendant(of: dock, matching: find.byType(EditableText)),
          'Signed in as the release account',
        );
        await tester.pump(focusChangeGuard);
        await tester.tap(inDock('Done'));
        await settle(tester);
        final sent = backend.sent.lastWhere((m) => m.hasAnswerAsk()).answerAsk;
        expect((sent.step, sent.text), (0, 'Signed in as the release account'));
        expect(session.current?.key, 'agent:mista/7');
        await delivered(
          tester,
          backend,
          session,
          procedure([done, pending, pending]),
        );
        expect(session.current?.key, 'agent:mista/7');
        expect(onStage('Make the app'), findsOneWidget);
        await tester.pump(const Duration(seconds: 7));
      });

      testWidgets("Reply on a step stays for its agent's answer, then Done "
          'on that step shows the next', (tester) async {
        final harness = await show(tester);
        final backend = harness.backend;
        backend.entriesById['mista/7'] = procedure([done, pending, pending]);
        await focusKey(tester);
        final session = focusSessionOf(backend)!;
        await tester.enterText(
          find.descendant(of: dock, matching: find.byType(EditableText)),
          'Which bundle?',
        );
        await tester.pump(focusChangeGuard);
        await tester.tap(inDock('Reply'));
        await settle(tester);
        expect(
          backend.sent.lastWhere((m) => m.hasAnswerAsk()).answerAsk.reply,
          isTrue,
        );
        // Its agent's turn: out of what waits for the person.
        backend.entriesById['mista/7'] = procedure([done, pending, pending])
          ..askPerson.state = AskPersonState.ASK_PERSON_STATE_ANSWERED
          ..askPerson.replied = true;
        backend.workspace.apply(workspace(mista: false));
        await settle(tester);
        expect(session.current?.key, 'agent:mista/7');
        // It answers: the step waits again, where the person is.
        await delivered(
          tester,
          backend,
          session,
          procedure([done, pending, pending], revision: 1)
            ..askPerson.thread.add(
              AskThreadMessage(text: 'The release one.', fromAgent: true),
            ),
          v: 2,
        );
        expect(session.current?.key, 'agent:mista/7');
        expect(onStage('Make the app'), findsOneWidget);
        holding(backend);
        await tester.pump(focusChangeGuard);
        await tester.tap(inDock('Done'));
        await settle(tester);
        expect(session.current?.key, 'agent:mista/7');
        await delivered(
          tester,
          backend,
          session,
          procedure([done, done, pending], revision: 1),
          v: 2,
        );
        expect(session.current?.key, 'agent:mista/7');
        expect(onStage('Upload the bundle'), findsOneWidget);
        await tester.pump(const Duration(seconds: 7));
      });

      testWidgets("Can't do this that asks what's in the way first, then "
          'Done on the step instead, shows the next step', (tester) async {
        final harness = await show(tester);
        final backend = harness.backend;
        backend.entriesById['mista/7'] = procedure([pending, pending, pending]);
        await focusKey(tester);
        final session = focusSessionOf(backend)!;
        holding(backend);
        await tester.pump(focusChangeGuard);
        await tester.tap(inDock("Can't do this"));
        await settle(tester);
        expect(find.textContaining("Say what's in the way"), findsOneWidget);
        expect(backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);
        await tester.tap(inDock('Done'));
        await settle(tester);
        final sent = backend.sent.lastWhere((m) => m.hasAnswerAsk()).answerAsk;
        expect((sent.step, sent.dismiss), (0, false));
        expect(session.current?.key, 'agent:mista/7');
        await delivered(
          tester,
          backend,
          session,
          procedure([done, pending, pending]),
        );
        expect(session.current?.key, 'agent:mista/7');
        expect(onStage('Make the app'), findsOneWidget);
        await tester.pump(const Duration(seconds: 7));
      });

      testWidgets("Can't do this, then its agent rewrites the step: it opens "
          'again on the stage, and Done on it shows the next', (tester) async {
        final harness = await show(tester);
        final backend = harness.backend;
        backend.entriesById['mista/7'] = procedure([done, pending, pending]);
        await focusKey(tester);
        final session = focusSessionOf(backend)!;
        holding(backend);
        await tester.enterText(
          find.descendant(of: dock, matching: find.byType(EditableText)),
          'No Create app button',
        );
        await tester.pump(focusChangeGuard);
        await tester.tap(inDock("Can't do this"));
        await settle(tester);
        expect(
          backend.sent.lastWhere((m) => m.hasAnswerAsk()).answerAsk.dismiss,
          isTrue,
        );
        // Delivered: stopped at step 2, for Mista.
        backend.onSend = null;
        backend.heldAs = null;
        backend.entriesById['mista/7'] = procedure([
          done,
          AskStepState.ASK_STEP_STATE_CANT,
          pending,
        ])..askPerson.state = AskPersonState.ASK_PERSON_STATE_DISMISSED;
        backend.workspace.apply(workspace(mista: false));
        NeedsYouEntries.of(backend).fetch(session.itemOf('agent:mista/7')!);
        await settle(tester);
        expect(session.current?.key, 'agent:mista/7');
        // Mista rewrites step 2 (ask_reply with steps): it opens there.
        await delivered(
          tester,
          backend,
          session,
          procedure(
            [done, pending, pending],
            texts: const [
              'Open the Play Console',
              'Choose Create app at the top right',
              'Upload the bundle',
            ],
            revision: 1,
          ),
          v: 2,
        );
        expect(session.current?.key, 'agent:mista/7');
        expect(onStage('Choose Create app at the top right'), findsOneWidget);
        holding(backend);
        await tester.pump(focusChangeGuard);
        await tester.tap(inDock('Done'));
        await settle(tester);
        expect(session.current?.key, 'agent:mista/7');
        await delivered(
          tester,
          backend,
          session,
          procedure([done, done, pending], revision: 1),
          v: 2,
        );
        expect(session.current?.key, 'agent:mista/7');
        expect(onStage('Upload the bundle'), findsOneWidget);
        await tester.pump(const Duration(seconds: 7));
      });
    });

    testWidgets('⌘⇧N: the queue and the oldest card, and back', (tester) async {
      await show(tester);
      expect(find.byType(NeedsYouFocus), findsNothing);
      await focusKey(tester);
      expect(find.byType(NeedsYouFocus), findsOneWidget);
      expect(find.byType(FocusQueue), findsOneWidget);
      // The newest first: Mista's.
      expect(onStage('Question 7'), findsOneWidget);
      expect(onStage('Question 1'), findsNothing);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      await settle(tester);
      expect(onStage('Question 1'), findsOneWidget);
      await tester.tap(find.text('Done'));
      await settle(tester);
      expect(find.byType(NeedsYouFocus), findsNothing);
    });

    testWidgets("the sidebar's Needs you opens focus mode at once, newest "
        'first; Done at the queue\'s top says its key on hover and leaves, '
        'the one way out', (tester) async {
      await show(tester);
      await tester.tap(find.text('Needs you'));
      await settle(tester);
      expect(find.byType(NeedsYouFocus), findsOneWidget);
      expect(find.byType(InboxView), findsNothing);
      expect(onStage('Question 7'), findsOneWidget);
      // One Done, in the queue, read as what it does.
      final done = find.byKey(const ValueKey('focus-done'));
      expect(
        find.descendant(of: find.byType(FocusQueue), matching: done),
        findsOneWidget,
      );
      expect(find.text('Done'), findsOneWidget);
      expect(find.bySemanticsLabel('Leave focus mode'), findsOneWidget);
      // Seen before the pointer finds it: filled at rest, as by touch.
      Color fill() =>
          ((tester
                      .widget<Container>(
                        find
                            .descendant(
                              of: done,
                              matching: find.byType(Container),
                            )
                            .first,
                      )
                      .decoration!
                  as BoxDecoration)
              .color!);
      final palette = Palette.of(tester.element(done));
      expect(fill(), palette.hover);
      // A pointer's hover shows, as with a mouse.
      FocusManager.instance.highlightStrategy =
          FocusHighlightStrategy.alwaysTraditional;
      addTearDown(
        () => FocusManager.instance.highlightStrategy =
            FocusHighlightStrategy.automatic,
      );
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: Offset.zero);
      addTearDown(mouse.removePointer);
      await mouse.moveTo(tester.getCenter(done));
      await tester.pump(const Duration(milliseconds: 400));
      await tester.pump(const Duration(milliseconds: 400));
      expect(fill(), palette.selected);
      expect(find.text('Leave focus mode · Esc'), findsOneWidget);
      await mouse.moveTo(Offset.zero);
      await tester.pump();
      await tester.tap(done);
      await settle(tester);
      expect(find.byType(NeedsYouFocus), findsNothing);
      expect(find.byType(InboxView), findsNothing);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets("Reconnecting… goes under the queue's title rather than "
        'breaking it', (tester) async {
      final harness = await show(tester);
      await focusKey(tester);
      final title = find.descendant(
        of: find.byType(FocusQueue),
        matching: find.text('Needs you'),
      );
      final line = tester.getSize(title).height;
      harness.backend.connected.value = false;
      await settle(tester);
      expect(find.text('Reconnecting…'), findsOneWidget);
      expect(tester.getSize(title).height, line, reason: 'one line still');
      expect(
        tester.getTopLeft(find.text('Reconnecting…')).dx,
        lessThan(
          tester.getTopLeft(find.byKey(const ValueKey('focus-done'))).dx,
        ),
      );
      harness.backend.connected.value = true;
      await settle(tester);
      expect(find.text('Reconnecting…'), findsNothing);
    });

    testWidgets("while its Claktory restarts for an update, the queue's "
        'header says so in place of Reconnecting…', (tester) async {
      final harness = await show(tester);
      await focusKey(tester);
      await harness.apply(
        tester,
        harness.backend.workspace.workspace.deepCopy()
          ..updateRestart = UpdateRestart(
            from: 'v0.1.31',
            to: 'v0.1.32',
            atMs: Int64(DateTime.now().millisecondsSinceEpoch),
          ),
      );
      harness.backend.connected.value = false;
      await settle(tester);
      expect(
        find.textContaining('is restarting for an update…'),
        findsOneWidget,
      );
      expect(find.text('Reconnecting…'), findsNothing);
    });

    testWidgets("an alert's row says when it came, as a request's does", (
      tester,
    ) async {
      final harness = await show(tester);
      await harness.apply(
        tester,
        harness.backend.workspace.workspace.deepCopy()
          ..alerts.add(
            Alert(
              id: 'a1',
              agentId: 'june',
              title: 'The account service is down',
              urgent: true,
              sentMs: Int64(
                DateTime.now()
                    .subtract(const Duration(minutes: 12))
                    .millisecondsSinceEpoch,
              ),
            ),
          ),
      );
      await focusKey(tester);
      expect(
        find.descendant(
          of: find.byType(FocusQueue),
          matching: find.text('12 min ago'),
        ),
        findsOneWidget,
      );
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets("Claktory's own alert on the stage has no conversation: no "
        'Conversation toggle, no column, C and ⇧⌘C leave the setting, and '
        'its row in the queue has the cog; the next request has them back', (
      tester,
    ) async {
      final harness = await show(tester);
      await harness.apply(
        tester,
        harness.backend.workspace.workspace.deepCopy()
          ..alerts.add(
            Alert(
              id: 'a1',
              title: 'This computer is running out of space',
              urgent: true,
              sentMs: Int64(DateTime.now().millisecondsSinceEpoch),
            ),
          ),
      );
      await focusKey(tester);
      final stage = find.byType(FocusStage);
      expect(
        find.descendant(
          of: stage,
          matching: find.text('This computer is running out of space'),
        ),
        findsWidgets,
      );
      expect(
        find.descendant(
          of: stage,
          matching: find.bySemanticsLabel('Conversation'),
        ),
        findsNothing,
      );
      expect(find.byType(FocusContext), findsNothing);
      expect(
        find.descendant(
          of: find.byType(FocusQueue),
          matching: find.byType(CogGlyph),
        ),
        findsOneWidget,
      );
      final layouts = harness.backend.sent
          .where((m) => m.hasSetFocusLayout())
          .length;
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      expect(
        harness.backend.sent.where((m) => m.hasSetFocusLayout()),
        hasLength(layouts),
      );
      expect(find.byType(FocusContext), findsNothing);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      await settle(tester);
      expect(
        find.descendant(
          of: stage,
          matching: find.bySemanticsLabel('Conversation'),
        ),
        findsOneWidget,
      );
      expect(find.byType(FocusContext), findsOneWidget);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets("an alert about this device on the stage: no Mark as read, "
        'a line saying where, and ⌘↩ reads nothing', (tester) async {
      final harness = await show(tester);
      harness.backend.deviceId = 'd7';
      await harness.apply(
        tester,
        harness.backend.workspace.workspace.deepCopy()
          ..agents.clear()
          ..alerts.add(
            Alert(
              id: 'a1',
              fromName: 'Studio',
              title: "Lisa's iPhone can now use Studio.",
              urgent: true,
              deviceId: 'd7',
              sentMs: Int64(DateTime.now().millisecondsSinceEpoch),
            ),
          ),
      );
      await focusKey(tester);
      final stage = find.byType(FocusStage);
      expect(
        find.descendant(of: stage, matching: find.text(aboutThisDevice)),
        findsOneWidget,
      );
      expect(
        find.descendant(of: stage, matching: find.text('Mark as read')),
        findsNothing,
      );
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await tester.tap(
        find.descendant(
          of: stage,
          matching: find.text("Lisa's iPhone can now use Studio."),
        ),
      );
      await settle(tester);
      expect([
        for (final message in harness.backend.sent)
          if (message.hasReadAlerts()) ...message.readAlerts.ids,
      ], isEmpty);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets('saving the recovery key: the stage says what waits and '
        'opens the form, with no conversation to go to', (tester) async {
      final harness = await show(tester);
      await harness.apply(
        tester,
        harness.backend.workspace.workspace.deepCopy()
          ..settings = Settings(name: 'Studio')
          ..vault = VaultState(
            exists: true,
            unlocked: true,
            recoveryKeyUnconfirmed: true,
          ),
      );
      await focusKey(tester);
      await tester.tap(
        find.descendant(
          of: find.byType(FocusQueue),
          matching: find.textContaining('Recovery key'),
        ),
      );
      await settle(tester);
      expect(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.textContaining('It opens your secrets'),
        ),
        findsOneWidget,
      );
      expect(find.text('Go to conversation'), findsNothing);
      await tester.tap(find.widgetWithText(Button, 'Save recovery key…'));
      await settle(tester);
      expect(find.byType(SaveRecoveryKeyForm), findsOneWidget);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets("an agent's alert goes to its conversation; a device waiting "
        'has none to go to', (tester) async {
      final harness = await show(tester);
      await harness.apply(
        tester,
        (_waiting(june: [1], devices: ['d1'])
            ..remote.pendingDevices.first.requestedMs = Int64(
              DateTime.now().millisecondsSinceEpoch,
            ))
          ..alerts.add(
            Alert(
              id: 'a1',
              agentId: 'june',
              title: 'The build broke',
              sentMs: Int64(DateTime.now().millisecondsSinceEpoch),
            ),
          ),
      );
      await focusKey(tester);
      Future<void> choose(String text) async {
        await tester.tap(
          find
              .descendant(
                of: find.byType(FocusQueue),
                matching: find.textContaining(text),
              )
              .first,
        );
        await settle(tester);
      }

      await choose('Allow a new device');
      expect(find.bySemanticsLabel('Go to conversation'), findsNothing);
      await choose('The build broke');
      await tester.tap(find.bySemanticsLabel('Go to conversation'));
      await settle(tester);
      expect(harness.backend.sent.last.selectAgent.agentId, 'june');
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets(
      "the conversation's chip drops the bubbles down under it, "
      'as it always did, and focus mode stays out of it',
      (tester) async {
        final harness = await show(tester);
        await harness.apply(
          tester,
          harness.backend.workspace.workspace.deepCopy()
            ..selectedAgentId = 'june',
        );
        await settle(tester);
        expect(
          find.descendant(
            of: find.byType(NeedsYouChip),
            matching: find.byType(AnimatedRotation),
          ),
          findsOneWidget,
        );
        await tester.tap(find.text('3 need you'));
        await settle(tester);
        expect(find.byType(NeedsYouFocus), findsNothing);
        expect(
          find.descendant(
            of: find.byType(NeedsYouChip),
            matching: find.byType(NeedsYouList),
          ),
          findsOneWidget,
        );
        await tester.tap(find.text('3 need you'));
        await settle(tester);
        expect(find.byType(NeedsYouList), findsNothing);
      },
      variant: TargetPlatformVariant({
        TargetPlatform.macOS,
        TargetPlatform.iOS,
      }),
    );

    testWidgets("focus mode leaves the window's own keys to the Mac: ⌘M "
        'minimizes, ⌘H hides, ⌘W closes, ⌘Q quits, wherever the keys are', (
      tester,
    ) async {
      await show(tester);
      await focusKey(tester);
      expect(find.byType(NeedsYouFocus), findsOneWidget);
      Future<bool> command(LogicalKeyboardKey key) async {
        await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
        final handled = await tester.sendKeyEvent(key);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
        return handled;
      }

      final keys = [
        LogicalKeyboardKey.keyM,
        LogicalKeyboardKey.keyH,
        LogicalKeyboardKey.keyW,
        LogicalKeyboardKey.keyQ,
      ];
      for (final key in keys) {
        expect(await command(key), isFalse, reason: key.keyLabel);
      }
      // Its own commands it takes: ⌘F finds in the queue.
      expect(await command(LogicalKeyboardKey.keyF), isTrue);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester);
      // In the answer's field too.
      await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
      await settle(tester);
      for (final key in keys) {
        expect(await command(key), isFalse, reason: key.keyLabel);
      }
      expect(find.byType(NeedsYouFocus), findsOneWidget);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets("the View menu's Focus on Needs You goes in and out", (
      tester,
    ) async {
      await show(tester);
      Future<void> menu() async {
        await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
          'factory/menu',
          const StandardMethodCodec().encodeMethodCall(
            const MethodCall('focusMode'),
          ),
          (_) {},
        );
        await settle(tester);
      }

      await menu();
      expect(find.byType(NeedsYouFocus), findsOneWidget);
      await menu();
      expect(find.byType(NeedsYouFocus), findsNothing);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets('Waiting · History in the queue: a History row shows its card '
        'on the stage as it ended, read only; Waiting is back to what '
        'waits', (tester) async {
      final harness = await show(tester);
      harness.backend.needsYouHistory = [
        NeedsYouRecord(
          kind: NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_QUESTION,
          agentId: 'june',
          agentName: 'June',
          seq: Int64(4),
          title: 'Question 4',
          outcome: NeedsYouOutcome.NEEDS_YOU_OUTCOME_APPROVED,
          decidedMs: Int64(_base.millisecondsSinceEpoch),
        ),
      ];
      harness.backend.entriesById['june/4'] = _ask(4, 90);
      await focusKey(tester);
      final queue = find.byType(FocusQueue);
      await tester.tap(
        find.descendant(of: queue, matching: find.text('History')),
      );
      await settle(tester);
      expect(
        find.descendant(of: queue, matching: find.text('Question 1')),
        findsNothing,
      );
      await tester.tap(
        find.descendant(of: queue, matching: find.text('Question 4')),
      );
      await settle(tester);
      expect(onStage('Question 4'), findsOneWidget);
      expect(find.byKey(const ValueKey('focus-history-ended')), findsOneWidget);
      // Read only: nothing answers it, ⌘↩ included.
      expect(
        tester.widget<FocusStage>(find.byType(FocusStage)).session.answerable,
        isFalse,
      );
      await tester.tap(
        find.descendant(of: queue, matching: find.text('Waiting')),
      );
      await settle(tester);
      expect(onStage('Question 7'), findsOneWidget);
    });

    testWidgets("a seal in History: its stage says when, never Decided, "
        'since no one decided it; a card the person answered says Decided', (
      tester,
    ) async {
      final harness = await show(tester);
      harness.backend.needsYouHistory = [
        NeedsYouRecord(
          kind: NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_SEALED,
          agentId: 'june',
          agentName: 'June',
          seq: Int64(5),
          title: 'June sealed passline.md',
          agentReason: 'As agreed',
          sealedPath: '/tmp/passline.md',
          outcome: NeedsYouOutcome.NEEDS_YOU_OUTCOME_CHANGED,
          decidedMs: Int64(
            _base.subtract(const Duration(minutes: 20)).millisecondsSinceEpoch,
          ),
        ),
        NeedsYouRecord(
          kind: NeedsYouRecordKind.NEEDS_YOU_RECORD_KIND_QUESTION,
          agentId: 'june',
          agentName: 'June',
          seq: Int64(4),
          title: 'Question 4',
          outcome: NeedsYouOutcome.NEEDS_YOU_OUTCOME_APPROVED,
          decidedMs: Int64(_base.millisecondsSinceEpoch),
        ),
      ];
      harness.backend.entriesById['june/4'] = _ask(4, 90);
      await focusKey(tester);
      final queue = find.byType(FocusQueue);
      await tester.tap(
        find.descendant(of: queue, matching: find.text('History')),
      );
      await settle(tester);
      await tester.tap(
        find.descendant(
          of: queue,
          matching: find.text('June sealed passline.md'),
        ),
      );
      await settle(tester);
      expect(find.textContaining('Decided'), findsNothing);
      expect(find.textContaining(' ago'), findsWidgets);
      await tester.tap(
        find.descendant(of: queue, matching: find.text('Question 4')),
      );
      await settle(tester);
      expect(find.textContaining('Decided'), findsOneWidget);
    });

    testWidgets('⌘F finds in the queue; Esc clears it, then leaves', (
      tester,
    ) async {
      await show(tester);
      await focusKey(tester);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyF);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      final field = find.byKey(const ValueKey('focus-find'));
      expect(field, findsOneWidget);
      await tester.enterText(
        find.descendant(of: field, matching: find.byType(EditableText)),
        'mista',
      );
      await settle(tester);
      final queue = find.byType(FocusQueue);
      expect(
        find.descendant(of: queue, matching: find.text('Question 7')),
        findsOneWidget,
      );
      expect(
        find.descendant(of: queue, matching: find.text('Question 1')),
        findsNothing,
      );
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester);
      expect(field, findsNothing);
      expect(
        find.descendant(of: queue, matching: find.text('Question 1')),
        findsOneWidget,
      );
      expect(find.byType(NeedsYouFocus), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester);
      expect(find.byType(NeedsYouFocus), findsNothing);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets('at its top, the queue stays put as requests come in under '
        'an urgent alert: nothing goes out of view', (tester) async {
      final harness = await show(tester);
      Workspace waitingOn(List<int> mista) =>
          (_waiting(june: [1, 2], mista: mista)
            ..alerts.add(
              Alert(
                id: 'a1',
                agentId: 'june',
                title: 'The account service is down',
                urgent: true,
                sentMs: Int64(DateTime.now().millisecondsSinceEpoch),
              ),
            ));
      for (final seq in [8, 9, 10]) {
        harness.backend.entriesById['mista/$seq'] = _ask(seq, 1);
      }
      await harness.apply(tester, waitingOn([7]));
      await focusKey(tester);
      final queue = find.byType(FocusQueue);
      Finder row(String text) =>
          find.descendant(of: queue, matching: find.textContaining(text));
      expect(row('The account service is down'), findsOneWidget);
      final top = tester.getTopLeft(row('The account service is down')).dy;
      await harness.apply(tester, waitingOn([7, 8, 9, 10]));
      await settle(tester);
      expect(row('Question 10'), findsOneWidget);
      expect(tester.getTopLeft(row('The account service is down')).dy, top);
      final pill = find.ancestor(
        of: find.byKey(const ValueKey('needs-you-new-above')),
        matching: find.byType(AnimatedOpacity),
      );
      expect(tester.widget<AnimatedOpacity>(pill.first).opacity, 0);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets('a find cleared leaves the queue scrolled as it was before, '
        'not held at the row found', (tester) async {
      final harness = await show(tester);
      for (var seq = 10; seq < 40; seq++) {
        harness.backend.entriesById['june/$seq'] = _ask(seq, seq);
      }
      await harness.apply(
        tester,
        harness.backend.workspace.workspace.deepCopy()
          ..agents.first.waitingSeqs.addAll([
            for (var seq = 10; seq < 40; seq++) Int64(seq),
          ]),
      );
      await focusKey(tester);
      final queue = find.byType(FocusQueue);
      ScrollPosition position() => tester
          .state<ScrollableState>(
            find.descendant(of: queue, matching: find.byType(Scrollable)).first,
          )
          .position;
      expect(position().pixels, 0);
      expect(position().maxScrollExtent, greaterThan(0));
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyF);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      await tester.enterText(
        find.descendant(
          of: find.byKey(const ValueKey('focus-find')),
          matching: find.byType(EditableText),
        ),
        'Question 39',
      );
      await settle(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester);
      expect(position().pixels, 0);
      expect(
        find.descendant(of: queue, matching: find.text('Question 7')),
        findsOneWidget,
      );
      expect(
        tester
            .getTopLeft(
              find.descendant(of: queue, matching: find.text('Question 7')),
            )
            .dy,
        lessThan(tester.getTopLeft(find.byType(FocusQueue)).dy + 200),
      );
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets('nothing left: Done is the stage\'s primary, and it leaves', (
      tester,
    ) async {
      final harness = await show(tester);
      harness.backend.workspace.apply(_waiting());
      await settle(tester);
      await focusKey(tester);
      final stage = find.byType(FocusStage);
      expect(
        find.descendant(of: stage, matching: find.text('Nothing needs you.')),
        findsOneWidget,
      );
      await tester.tap(find.descendant(of: stage, matching: find.text('Done')));
      await settle(tester);
      expect(find.byType(NeedsYouFocus), findsNothing);
    });

    testWidgets("on Android Needs you has no Focus mode", (tester) async {
      await show(tester);
      await tester.tap(find.text('Needs you'));
      await settle(tester);
      expect(find.text('Waiting'), findsOneWidget);
      expect(find.text('Focus mode'), findsNothing);
    }, variant: TargetPlatformVariant.only(TargetPlatform.android));

    testWidgets("the stage's answer bar takes files, as the card does: the "
        'paperclip, and what is dropped while its field has the keys '
        "(Zucchero's row 666)", (tester) async {
      final folder = Directory.systemTemp.createTempSync('focus-files');
      addTearDown(() => folder.deleteSync(recursive: true));
      final logo = '${folder.path}/logo.png';
      final notes = '${folder.path}/notes.txt';
      File(logo).writeAsBytesSync(List.filled(3000, 7));
      File(notes).writeAsStringSync('x' * 2048);
      final window =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      window.setMockMethodCallHandler(const MethodChannel('factory/window'), (
        call,
      ) async {
        if (call.method == 'pickFiles') return [logo];
        return null;
      });
      addTearDown(
        () => window.setMockMethodCallHandler(
          const MethodChannel('factory/window'),
          null,
        ),
      );
      Future<void> io() async {
        for (var i = 0; i < 12; i++) {
          await tester.pump();
          await tester.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 10)),
          );
        }
        await settle(tester);
      }

      final harness = await show(tester);
      await focusKey(tester);
      expect(onStage('Question 7'), findsOneWidget);
      final waiting = harness.backend.attachments;
      final key = cardFilesKey('mista', 'q7');
      final clip = find.descendant(
        of: find.byType(FocusStage),
        matching: find.byWidgetPredicate(
          (widget) => widget is GlyphButton && widget.label == 'Attach files',
        ),
      );
      expect(clip, findsOneWidget);
      await tester.tap(clip);
      await io();
      expect(waiting.of(key).map((file) => file.name), ['logo.png']);
      // On the card, under its words.
      expect(onStage('logo.png'), findsOneWidget);
      // Into the field: what's dropped on the window comes here.
      await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
      await settle(tester);
      expect(FileDrop.divertedTo.value, 'your answer to Mista');
      FileDrop.deliver([notes]);
      await io();
      expect(waiting.of(key).map((file) => file.name), [
        'logo.png',
        'notes.txt',
      ]);
      expect(waiting.of('mista'), isEmpty);
      // Dropped on the request's words, the keys out of its field: its
      // answer's all the same.
      waiting.remove(key, waiting.of(key).last);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester);
      expect(FileDrop.divertedTo.value, isNull);
      final title = tester.getCenter(onStage('Question 7'));
      await fromWindow(tester, 'filesDropped', {
        'paths': [notes],
        'x': title.dx,
        'y': title.dy,
      });
      await io();
      expect(waiting.of(key).map((file) => file.name), [
        'logo.png',
        'notes.txt',
      ]);
      expect(waiting.of('mista'), isEmpty);
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets('a second click on Approve 200 ms after the first, landing on '
        'the request come up next, answers nothing: a card just come takes no '
        'click for a moment', (tester) async {
      final harness = await show(tester);
      await focusKey(tester);
      await tester.pump(focusArriveGuard);
      List<int> answered() => [
        for (final m in harness.backend.sent)
          if (m.hasAnswerAsk()) m.answerAsk.seq.toInt(),
      ];
      final approve = tester.getCenter(find.text('Approve'));
      await tester.tapAt(approve);
      await tester.pump();
      expect(answered(), [7]);
      harness.backend.workspace.apply(
        _waiting(june: [1, 2])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1',
      );
      await tester.pump();
      await tester.pump();
      expect(onStage('Question 1'), findsOneWidget);
      await tester.pump(const Duration(milliseconds: 200));
      expect(tester.getCenter(find.text('Approve')), approve);
      await tester.tapAt(approve);
      await settle(tester);
      expect(answered(), [7]);
      await tester.pump(focusArriveGuard);
      await tester.pump();
      await tester.tapAt(approve);
      await settle(tester);
      expect(answered(), [7, 1]);
    });

    testWidgets('⇧⌘R resolves a request picked from the list while the '
        "one before's field had the keys, as its Resolve button does, "
        'without a click into its field first', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final harness = Harness(
        _waiting(june: [1, 2], mista: [7])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1',
      );
      harness.backend.entriesById
        ..['june/1'] = (_ask(1, 30)
          ..askPerson.thread.addAll([
            AskThreadMessage(text: 'Which branch?'),
            AskThreadMessage(text: 'main.', fromAgent: true),
          ]))
        ..['june/2'] = _ask(2, 60)
        ..['mista/7'] = _ask(7, 5);
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      expect(onStage('Question 7'), findsOneWidget);
      // The keys in the dock's field, as after a reply.
      await tester.tap(
        find.descendant(
          of: find.byKey(const ValueKey('focus-dock')),
          matching: find.byType(EditableText),
        ),
      );
      await settle(tester);
      await tester.tap(
        find
            .descendant(
              of: find.byType(FocusQueue),
              matching: find.text('Question 1'),
            )
            .first,
      );
      await settle(tester);
      await tester.pump(focusArriveGuard);
      expect(onStage('Resolve'), findsWidgets);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      final resolved = [
        for (final m in harness.backend.sent)
          if (m.hasAnswerAsk() && m.answerAsk.resolve) m.answerAsk.seq.toInt(),
      ];
      expect(resolved, [1]);
    });

    testWidgets('a question that wants a written answer offers no Reply '
        'before any talk: Return sends the words as its answer', (
      tester,
    ) async {
      final harness = await show(tester);
      harness.backend.entriesById['mista/7'] = _ask(7, 5, text: true);
      await focusKey(tester);
      final session = tester
          .widget<FocusStage>(find.byType(FocusStage))
          .session;
      NeedsYouEntries.of(harness.backend).fetch(session.current!);
      await settle(tester);
      await tester.pump(focusChangeGuard);
      await settle(tester);
      final dock = find.byKey(const ValueKey('focus-dock'));
      expect(
        find.descendant(of: dock, matching: find.text('Reply')),
        findsNothing,
      );
      await tester.enterText(
        find.descendant(of: dock, matching: find.byType(EditableText)),
        'Tuesday',
      );
      await settle(tester);
      await tester.testTextInput.receiveAction(TextInputAction.send);
      await settle(tester);
      final answer = harness.backend.sent
          .lastWhere((m) => m.hasAnswerAsk())
          .answerAsk;
      expect(answer.seq.toInt(), 7);
      expect(answer.reply, isFalse);
      expect(answer.text, 'Tuesday');
    });

    testWidgets('answered with its own button, the next card comes up', (
      tester,
    ) async {
      final harness = await show(tester);
      await focusKey(tester);
      await tester.tap(find.text('Approve'));
      await settle(tester);
      expect(harness.last.answerAsk.seq.toInt(), 7);
      harness.backend.workspace.apply(
        _waiting(june: [1, 2])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1',
      );
      await tester.pump();
      await tester.pump();
      expect(find.text('Approved · Mista'), findsOneWidget);
      expect(onStage('Question 1'), findsOneWidget);
      await tester.pump(focusReceiptFor);
      await settle(tester);
      expect(find.text('Approved · Mista'), findsNothing);
    });

    // What the card on the stage publishes (Illuso's CardAnswer): here a
    // stand-in with its own field, recording what the keys did. The real
    // card publishes its own after each frame it builds in; the stand-in
    // takes its place again each time, as the card's.
    // Returns how to publish the stand-in anew (its words typed, say).
    void Function(CardAnswer) stand(WidgetTester tester, CardAnswer answer) {
      final dock = tester
          .element(find.byType(NeedsYouCard))
          .getInheritedWidgetOfExactType<AnswerDock>()!;
      var mine = answer.withKey(dock.itemKey ?? answer.key);
      final notifier = dock.answer;
      void keep() {
        final now = notifier.value;
        if (now != null && !identical(now, mine) && now.key == mine.key) {
          notifier.value = mine;
        }
      }

      notifier
        ..value = mine
        ..addListener(keep);
      addTearDown(() {
        try {
          notifier.removeListener(keep);
        } on Object {
          // Gone with the stage.
        }
      });
      return (next) => notifier.value = mine = next.withKey(mine.key);
    }

    Future<void> cmd(WidgetTester tester, LogicalKeyboardKey key) async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(key);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await tester.pump();
    }

    Future<(List<String>, TextEditingController)> publish(
      WidgetTester tester, {
      Object? refuse,
      Future<void>? accepted,
      bool wantsText = false,
    }) async {
      final did = <String>[];
      final field = TextEditingController();
      addTearDown(field.dispose);
      // As ask_card.dart publishes it: a card that asks for words has
      // them as its yes (Answer), never typed, and no yes while empty.
      CardAnswer make() {
        final words = field.text.trim().isNotEmpty;
        return CardAnswer(
          docked: true,
          field: field,
          wantsText: wantsText,
          yes: wantsText ? 'Answer' : 'Approve',
          no: 'Dismiss',
          typed: words && !wantsText,
          onYes: wantsText && !words
              ? null
              : () async {
                  did.add(wantsText ? 'yes ${field.text}' : 'yes');
                  if (refuse != null) throw refuse;
                  await accepted;
                },
          onSubmit: () async => did.add('submit ${field.text}'),
          onNo: (reason) async => did.add('no $reason'),
        );
      }

      final update = stand(tester, make());
      // The card says words are typed as they are.
      field.addListener(() => update(make()));
      await tester.pump();
      return (did, field);
    }

    testWidgets("⌘↩ is the card's yes: sent, it moves on once accepted", (
      tester,
    ) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = await show(tester);
      await focusKey(tester);
      final ack = Completer<void>();
      final (did, _) = await publish(tester, accepted: ack.future);
      // The dock at the stage's foot: its keys are in the Focus menu, never
      // printed beside its buttons.
      expect(find.byKey(const ValueKey('focus-dock')), findsOneWidget);
      expect(find.text('⌘↩'), findsNothing);
      expect(find.text('⌘⌫'), findsNothing);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, ['yes']);
      expect(find.text('Sending…'), findsOneWidget);
      ack.complete();
      harness.backend.workspace.apply(
        _waiting(june: [1, 2])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1',
      );
      await tester.pump();
      await tester.pump();
      expect(onStage('Question 1'), findsOneWidget);
      await tester.pump(focusReceiptFor);
      await settle(tester);
    });

    Finder dockButton(String label) => find.ancestor(
      of: find.descendant(
        of: find.byKey(const ValueKey('focus-dock')),
        matching: find.text(label),
      ),
      matching: find.byType(Button),
    );

    // The next card comes up while [key] is held.
    Future<(List<String>, TextEditingController)> nextHolding(
      WidgetTester tester,
      LogicalKeyboardKey key,
    ) async {
      await show(tester);
      await focusKey(tester);
      await tester.sendKeyDownEvent(key);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      await settle(tester);
      expect(onStage('Question 1'), findsOneWidget);
      return publish(tester);
    }

    testWidgets('a key still held as a card comes up keeps ⌘↩ waiting until '
        "it's let go, never the card's buttons", (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final (did, _) = await nextHolding(tester, LogicalKeyboardKey.keyA);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, isEmpty);
      expect(tester.widget<Button>(dockButton('Approve')).onPressed, isNotNull);
      expect(tester.widget<Button>(dockButton('Dismiss')).onPressed, isNotNull);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyA);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, ['yes']);
    });

    testWidgets("a key whose letting go the app missed leaves a click on the "
        "card's Approve answering", (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final (did, _) = await nextHolding(tester, LogicalKeyboardKey.keyA);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, isEmpty);
      expect(tester.widget<Button>(dockButton('Approve')).onPressed, isNotNull);
      await tester.tap(dockButton('Approve'));
      await tester.pump();
      expect(did, ['yes']);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyA);
      await tester.pump(focusReceiptFor);
      await settle(tester);
    });

    testWidgets("a key whose letting go the app missed: ⌘↩ answers again "
        'once the app is back at the front, and on later cards', (
      tester,
    ) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final (did, _) = await nextHolding(tester, LogicalKeyboardKey.keyA);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, isEmpty);
      // Away (⌘-Tab, say), the key let go there, and back.
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump();
      expect(did, isEmpty);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, ['yes']);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      await settle(tester);
      final (later, _) = await publish(tester);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(later, ['yes']);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyA);
      await tester.pump(focusReceiptFor);
      await settle(tester);
    });

    testWidgets("a key whose letting go the app missed: ⌘↩ answers again "
        'after a click on the stage', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final (did, _) = await nextHolding(tester, LogicalKeyboardKey.keyA);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, isEmpty);
      await tester.tap(onStage('Question 1'));
      await tester.pump();
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, ['yes']);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.keyA);
      await tester.pump(focusReceiptFor);
      await settle(tester);
    });

    testWidgets('refused, the card stays and nothing moves on', (tester) async {
      await show(tester);
      await focusKey(tester);
      final (did, _) = await publish(
        tester,
        refuse: const RequestFailure('The card changed while you answered.'),
      );
      await cmd(tester, LogicalKeyboardKey.enter);
      await tester.pump();
      expect(did, ['yes']);
      expect(find.text('Sending…'), findsNothing);
      expect(onStage('Question 7'), findsOneWidget);
    });

    testWidgets('nothing sent (a confirmation cancelled): it stays, with '
        'no error', (tester) async {
      await show(tester);
      await focusKey(tester);
      final (did, _) = await publish(tester, refuse: const AnswerNotSent());
      await cmd(tester, LogicalKeyboardKey.enter);
      await tester.pump();
      expect(did, ['yes']);
      expect(find.text('Sending…'), findsNothing);
      expect(onStage('Question 7'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });

    testWidgets('answered on a long-named device, its row says so whole on '
        'its second line, in a narrow queue', (tester) async {
      final harness = Harness(_waiting(june: [1], mista: [7]));
      tester.view.physicalSize = const Size(900, 700);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      harness.backend.entriesById
        ..['june/1'] = _ask(1, 30)
        ..['mista/7'] = _ask(7, 5);
      final session = FocusSession(harness.backend);
      addTearDown(session.dispose);
      await harness.show(
        tester,
        home: Align(
          alignment: Alignment.topLeft,
          child: FocusQueue(session: session, width: 200),
        ),
      );
      await settle(tester);
      harness.backend.entriesById['mista/7'] = _ask(7, 5)
        ..answeredOn = AnsweredOn(
          deviceId: 'd9',
          deviceName: "Matt's iPad Pro (13-inch, M4)",
        );
      harness.backend.workspace.apply(_waiting(june: [1]));
      await settle(tester);
      expect(tester.takeException(), isNull);
      expect(
        find.text("Answered on Matt's iPad Pro (13-inch, M4)"),
        findsOneWidget,
      );
    });

    testWidgets("1–9 choose among a card's choices, sending nothing", (
      tester,
    ) async {
      await show(tester);
      await focusKey(tester);
      final chose = <int>[];
      stand(
        tester,
        CardAnswer(
          docked: false,
          yes: 'Give',
          no: '',
          onYes: () async => chose.add(-1),
          choices: [
            for (var i = 0; i < 3; i++)
              CardChoice('AWS $i', chosen: false, choose: () => chose.add(i)),
          ],
        ),
      );
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.digit2);
      await tester.sendKeyEvent(LogicalKeyboardKey.digit9);
      expect(chose, [1]);
    });

    testWidgets('a card with something to show once answered stays on the '
        'stage until the person moves on', (tester) async {
      final harness = await show(tester);
      await focusKey(tester);
      stand(
        tester,
        CardAnswer(
          docked: false,
          yes: 'Make invite',
          no: '',
          keep: true,
          onYes: () async {},
        ),
      );
      await tester.pump();
      await cmd(tester, LogicalKeyboardKey.enter);
      harness.backend.workspace.apply(
        _waiting(june: [1, 2])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1',
      );
      await settle(tester);
      expect(onStage('Question 7'), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      await settle(tester);
      expect(onStage('Question 1'), findsOneWidget);
    });

    testWidgets('a card that runs something takes ⌘↩ twice; a click runs it '
        'at once', (tester) async {
      await show(tester);
      await focusKey(tester);
      final ran = <String>[];
      final field = TextEditingController();
      addTearDown(field.dispose);
      stand(
        tester,
        CardAnswer(
          docked: true,
          field: field,
          yes: 'Execute',
          no: 'Decline',
          pressTwice: true,
          onYes: () async => ran.add('run'),
          onNo: (reason) async {},
        ),
      );
      await tester.pump();
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(ran, isEmpty);
      expect(find.text('Press ⌘↩ again to run'), findsOneWidget);
      await tester.pump(focusPressAgainWithin);
      expect(find.text('Press ⌘↩ again to run'), findsNothing);
      await cmd(tester, LogicalKeyboardKey.enter);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(ran, ['run']);
      await tester.tap(find.text('Execute'));
      await tester.pump();
      expect(ran, ['run', 'run']);
    });

    testWidgets("moving on drops the card before's answer", (tester) async {
      await show(tester);
      await focusKey(tester);
      await publish(tester);
      final session = tester
          .widget<FocusStage>(find.byType(FocusStage))
          .session;
      final before = session.answer.value!.key;
      expect(before, 'agent:mista/7');
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      // Gone as the stage moves, before the next card publishes its own.
      expect(session.answer.value, isNull);
      await settle(tester);
      expect(session.answer.value?.key, isNot(before));
    });

    testWidgets("⌘⌫ on a step, its field empty and focused or not, asks "
        "what's in the way, then says Can't do this", (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = await show(tester);
      harness.backend.entriesById['mista/7'] = _ask(7, 5)
        ..askPerson.steps.addAll([
          AskStep(text: 'Open System Settings'),
          AskStep(text: 'Choose Login Items'),
        ]);
      await focusKey(tester);
      final field = find.descendant(
        of: find.byKey(const ValueKey('focus-dock')),
        matching: find.byType(EditableText),
      );
      await tester.tap(field);
      await settle(tester);
      await cmd(tester, LogicalKeyboardKey.backspace);
      await settle(tester);
      expect(find.textContaining("Say what's in the way"), findsOneWidget);
      expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);
      // Clicked away from the field, it's the same.
      await tester.tapAt(tester.getCenter(onStage('Open System Settings')));
      await settle(tester);
      await cmd(tester, LogicalKeyboardKey.backspace);
      await settle(tester);
      final stopped = harness.backend.sent
          .lastWhere((m) => m.hasAnswerAsk())
          .answerAsk;
      expect(
        (stopped.seq.toInt(), stopped.step, stopped.dismiss),
        (7, 0, true),
      );
    });

    testWidgets("a short request's answer sits at the stage's foot, as tall "
        'as its field and buttons, as it does once replied', (tester) async {
      await show(tester);
      await focusKey(tester);
      expect(onStage('Question 7'), findsOneWidget);
      final dock = tester.getRect(find.byKey(const ValueKey('focus-dock')));
      final stage = tester.getRect(find.byType(FocusStage));
      expect(stage.bottom - dock.bottom, lessThanOrEqualTo(Space.xl));
      final field = tester.getRect(
        find.descendant(
          of: find.byKey(const ValueKey('focus-dock')),
          matching: find.byType(EditableText),
        ),
      );
      final approve = tester.getRect(
        find.descendant(
          of: find.byKey(const ValueKey('focus-dock')),
          matching: find.text('Approve'),
        ),
      );
      // Nothing but its padding under the buttons, nothing over the field.
      expect(dock.bottom - approve.bottom, lessThan(Space.xl + 16));
      expect(field.top - dock.top, lessThan(Space.xl + 8));
    });

    testWidgets('⌘⌫ dismisses at once, asking nothing; what\'s typed goes '
        "with it as the person's comment", (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      try {
        final harness = await show(tester);
        await focusKey(tester);
        expect(onStage('Question 7'), findsOneWidget);
        await cmd(tester, LogicalKeyboardKey.backspace);
        await settle(tester);
        final plain = harness.backend.sent
            .lastWhere((m) => m.hasAnswerAsk())
            .answerAsk;
        expect(plain.seq.toInt(), 7);
        expect(plain.dismiss, isTrue);
        expect(plain.text, isEmpty);
        await harness.apply(
          tester,
          _waiting(june: [1, 2])
            ..projects.add(Project(id: 'p1', name: 'Factory'))
            ..agents.first.projectId = 'p1',
        );
        await settle(tester);
        expect(onStage('Question 1'), findsOneWidget);
        await tester.pump(focusChangeGuard);
        await tester.enterText(
          find.descendant(
            of: find.byType(FocusStage),
            matching: find.byType(EditableText),
          ),
          'Not this week.',
        );
        await settle(tester);
        // Out of the field, its words kept.
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await tester.pump();
        await cmd(tester, LogicalKeyboardKey.backspace);
        await settle(tester);
        final said = harness.backend.sent
            .lastWhere((m) => m.hasAnswerAsk())
            .answerAsk;
        expect(said.seq.toInt(), 1);
        expect(said.dismiss, isTrue);
        expect(said.text, 'Not this week.');
      } finally {
        debugDefaultTargetPlatformOverride = null;
      }
    });

    testWidgets('typed: ⌘↩ and Return submit the words; Return on an empty '
        'field does nothing', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      await show(tester);
      await focusKey(tester);
      final (did, field) = await publish(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
      await tester.pump();
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(did, isEmpty);
      await tester.enterText(find.byType(EditableText), 'Use the 2nd');
      await tester.pump();
      expect(find.text('Submit'), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pump();
      expect(did, ['submit Use the 2nd']);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, ['submit Use the 2nd', 'submit Use the 2nd']);
      // ⌘⌫ in the field is the field's.
      await cmd(tester, LogicalKeyboardKey.backspace);
      expect(did, hasLength(2));
      expect(field.text, isNot('Use the 2nd'));
    });

    testWidgets('typed: the text input\'s Send submits the words (an iPad\'s '
        'text view can keep Return from the keys: row 730); empty sends '
        'nothing; Shift-Return types a new line', (tester) async {
      await show(tester);
      await focusKey(tester);
      final (did, field) = await publish(tester);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
      await tester.pump();
      final text = tester.widget<EditableText>(find.byType(EditableText));
      expect(text.textInputAction, TextInputAction.send);
      await tester.testTextInput.receiveAction(TextInputAction.send);
      await tester.pump();
      expect(did, isEmpty);
      await tester.enterText(find.byType(EditableText), 'One');
      await tester.pump();
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.pump();
      expect(did, isEmpty);
      expect(field.text, 'One\n');
      await tester.enterText(find.byType(EditableText), 'One\nTwo');
      await tester.pump();
      await tester.testTextInput.receiveAction(TextInputAction.send);
      await tester.pump();
      expect(did, ['submit One\nTwo']);
    });

    // A yes moves the card on once it's sent: each way on a card of its own.
    for (final (how, send) in [
      (
        'the text input\'s Send',
        (WidgetTester tester) async {
          await tester.testTextInput.receiveAction(TextInputAction.send);
        },
      ),
      (
        'Return',
        (WidgetTester tester) async {
          await tester.sendKeyEvent(LogicalKeyboardKey.enter);
        },
      ),
    ]) {
      testWidgets('a card that asks for words: $how answers with them; '
          'empty, nothing', (tester) async {
        await show(tester);
        await focusKey(tester);
        final (did, _) = await publish(tester, wantsText: true);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
        await tester.pump();
        await send(tester);
        await tester.pump();
        expect(did, isEmpty);
        await tester.enterText(find.byType(EditableText), 'Blue');
        await tester.pump();
        expect(find.text('Answer'), findsOneWidget);
        await send(tester);
        await tester.pump();
        expect(did, ['yes Blue']);
      });
    }

    testWidgets('held, ⌘↩ records into the field instead, and sends nothing', (
      tester,
    ) async {
      await show(tester);
      await focusKey(tester);
      final (did, _) = await publish(tester);
      final session = tester
          .widget<FocusStage>(find.byType(FocusStage))
          .session;
      // The stage's field takes what's said.
      expect(session.say, isNotNull);
      final say = _Say();
      session.say = say;
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.enter);
      await tester.pump(focusHoldToSay ~/ 2);
      expect(say.did, isEmpty);
      await tester.pump(focusHoldToSay);
      expect(say.did, ['start']);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.enter);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await tester.pump();
      expect(say.did, ['start', 'end']);
      expect(did, isEmpty);
    });

    testWidgets("the queue says what waits on the other Claktories; a tap "
        'carries on in focus mode there', (tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final connections = Connections(MemoryConnectionStorage());
      final nixos = parsePairingCode(
        'factory://?t=${'a' * 64}&name=nixos&e=${'c' * 64}',
      );
      final backends = <String, RecordingBackend>{};
      connections.use(nixos);
      connections.use(null);
      await tester.pumpWidget(
        FactoryApp(
          drafts: DeviceDrafts(MemoryDraftStorage()),
          connections: connections,
          localBackend: true,
          open: (target) {
            final backend = RecordingBackend()..connectTo(target);
            backend.workspace.apply(
              (target == null ? _waiting(june: [1]) : _waiting(mista: [7, 8]))
                // Named: no first-launch step over the window.
                ..settings = Settings(userName: 'Matt'),
            );
            return backends[target?.code ?? ''] = backend;
          },
        ),
      );
      await pumpFrames(tester);
      await focusKey(tester);
      expect(find.byType(NeedsYouFocus), findsOneWidget);
      await tester.tap(find.text('nixos · 2'));
      await pumpFrames(tester);
      expect(connections.current?.code, nixos!.code);
      expect(find.byType(NeedsYouFocus), findsOneWidget);
      expect(focusModeOf(backends[nixos.code]!).value, isTrue);
      expect(find.text('nixos · 2'), findsNothing);
    });

    testWidgets('only other Claktories waiting: the stage says so, with '
        "theirs under it, and Done", (tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final connections = Connections(MemoryConnectionStorage());
      final nixos = parsePairingCode(
        'factory://?t=${'a' * 64}&name=nixos&e=${'c' * 64}',
      );
      final backends = <String, RecordingBackend>{};
      connections.use(nixos);
      connections.use(null);
      await tester.pumpWidget(
        FactoryApp(
          drafts: DeviceDrafts(MemoryDraftStorage()),
          connections: connections,
          localBackend: true,
          open: (target) {
            final backend = RecordingBackend()..connectTo(target);
            backend.workspace.apply(
              (target == null ? _waiting() : _waiting(mista: [7, 8]))
                ..settings = Settings(userName: 'Matt'),
            );
            return backends[target?.code ?? ''] = backend;
          },
        ),
      );
      await pumpFrames(tester);
      await focusKey(tester);
      final stage = find.byType(FocusStage);
      expect(
        find.descendant(
          of: stage,
          matching: find.textContaining('Nothing needs you on '),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(of: stage, matching: find.text('nixos · 2')),
        findsOneWidget,
      );
      // Its own Done, the queue's way out too.
      await tester.tap(find.descendant(of: stage, matching: find.text('Done')));
      await pumpFrames(tester);
      expect(find.byType(NeedsYouFocus), findsNothing);
    });

    testWidgets("Context follows the card's conversation without selecting "
        'it, with the card as a line and the box at its foot', (tester) async {
      final harness = await show(tester);
      await focusKey(tester);
      Iterable<WatchTranscript> watched() => harness.backend.sent
          .where((m) => m.hasWatchTranscript())
          .map((m) => m.watchTranscript);
      expect(watched().last, WatchTranscript(agentId: 'mista'));
      expect(find.text('Loading the conversation…'), findsOneWidget);
      harness.backend.watchedTranscript.load(
        Transcript(
          agentId: 'mista',
          entries: [
            Entry(
              seq: Int64(6),
              timestampMs: Int64(
                _base
                    .subtract(const Duration(minutes: 61))
                    .millisecondsSinceEpoch,
              ),
              user: UserText(text: 'Ship the migration'),
            ),
            _ask(7, 5),
          ],
        ),
      );
      await settle(tester);
      final context = find.byType(FocusContext);
      Finder inContext(Finder finder) =>
          find.descendant(of: context, matching: finder);
      expect(inContext(find.text('Ship the migration')), findsOneWidget);
      // In Mista's colors, as its own conversation has them.
      final tints = AgentTints.of(
        tester.element(inContext(find.text('Ship the migration'))),
      );
      expect(tints?.own, agentColors['green']);
      expect(tints?.byId['june'], agentColors['violet']);
      expect(inContext(find.text('▸ This request')), findsOneWidget);
      expect(inContext(find.text('Question 7')), findsNothing);
      expect(inContext(find.byType(MessageBox)), findsOneWidget);
      // Nothing selected: the other devices' view stays.
      expect(harness.backend.sent.where((m) => m.hasSelectAgent()), isEmpty);
      // The keys stay with the card.
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      await settle(tester);
      expect(watched().last, WatchTranscript(agentId: 'june'));
      expect(onStage('Question 1'), findsOneWidget);
      // C hides it; leaving stops watching.
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC);
      await settle(tester);
      expect(context, findsNothing);
      expect(watched().last, WatchTranscript());
    });

    testWidgets("Context beside the stage has a header as tall as the "
        "stage's, its divider running on from the stage's", (tester) async {
      await show(tester);
      await focusKey(tester);
      final header = find.byType(FocusContextHeader);
      expect(
        find.descendant(of: header, matching: find.text('Conversation')),
        findsOneWidget,
      );
      final stageHeader = find
          .descendant(
            of: find.byType(FocusStage),
            matching: find.byType(WindowDrag),
          )
          .first;
      expect(tester.getRect(header).top, tester.getRect(stageHeader).top);
      expect(tester.getRect(header).bottom, tester.getRect(stageHeader).bottom);
      expect(
        tester.getRect(find.byType(FocusContext)).top,
        tester.getRect(header).bottom,
      );
    });

    testWidgets('in a window too narrow for Context beside the stage, it '
        "starts closed, so the stage's answers stay in reach; its button "
        'opens it over the stage; widened, it is back beside (row 1608)', (
      tester,
    ) async {
      await show(tester);
      tester.view.physicalSize = const Size(1123, 900);
      await settle(tester);
      await focusKey(tester);
      final context = find.byType(FocusContext);
      expect(context, findsNothing);
      expect(onStage('Question 7'), findsOneWidget);
      await tester.tap(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.text('Conversation'),
        ),
      );
      await settle(tester);
      expect(context, findsOneWidget);
      tester.view.physicalSize = const Size(1440, 900);
      await settle(tester);
      expect(context, findsOneWidget);
      tester.view.physicalSize = const Size(1123, 900);
      await settle(tester);
      expect(context, findsNothing);
    });

    testWidgets('in a narrow window at a large text size, a queue row whose '
        'wait reads long puts it on a line of its own', (tester) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final harness = Harness(
        _waiting(june: [1, 2], mista: [7])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1',
      );
      harness.backend.entriesById
        ..['june/1'] = _ask(1, 400 * 24 * 60)
        ..['june/2'] = _ask(2, 2 * 24 * 60)
        ..['mista/7'] = _ask(7, 0);
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      Finder inQueue(String text) => find.descendant(
        of: find.byType(FocusQueue),
        matching: find.text(text),
      );
      // Where the wait sits in the lines it shares with who asks: in their
      // top half beside the name, in the bottom half under it.
      bool under(String age) {
        final lines = tester.getRect(
          find
              .ancestor(of: inQueue(age), matching: find.byType(LayoutBuilder))
              .first,
        );
        return tester.getRect(inQueue(age)).top > lines.center.dy;
      }

      expect(under('just now'), isFalse, reason: 'beside, while it fits');

      tester.view.physicalSize = const Size(820, 900);
      tester.platformDispatcher.textScaleFactorTestValue = 1.6;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await settle(tester);
      expect(tester.takeException(), isNull);
      expect(under('just now'), isTrue);
      expect(under('400 days ago'), isTrue);
      expect(under('2 days ago'), isTrue);
    });

    /// Focus mode at Mista's question, with the mic offered and what's
    /// said into it heard as [words] once [heard] completes.
    Future<(Harness, FakeRecorder)> sayingOnStage(
      WidgetTester tester,
      Completer<String> heard,
    ) async {
      voiceMessagesOn = true;
      final was = deviceRecorder;
      final recorder = FakeRecorder();
      deviceRecorder = recorder;
      addTearDown(() => deviceRecorder = was);
      final wasTranscribe = transcribeRecording;
      transcribeRecording = (backend, recording) => heard.future;
      addTearDown(() => transcribeRecording = wasTranscribe);
      final harness = await show(tester);
      await harness.apply(
        tester,
        harness.backend.workspace.workspace.deepCopy()
          ..speechModel = SpeechModel(
            state: SpeechModelState.SPEECH_MODEL_STATE_READY,
          ),
      );
      await focusKey(tester);
      expect(onStage('Question 7'), findsOneWidget);
      await tester.tap(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.byKey(const ValueKey('dictate')),
        ),
      );
      await io(tester);
      expect(recorder.recordingInto, isNotNull);
      return (harness, recorder);
    }

    testWidgets('Approve pressed while recording stops it, and its words go '
        "with the answer as the person's comment", (tester) async {
      final heard = Completer<String>();
      final (harness, recorder) = await sayingOnStage(tester, heard);
      await tester.tap(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.text('Approve'),
        ),
      );
      await io(tester);
      expect(recorder.recordingInto, isNull, reason: 'stopped at once');
      expect(find.text(addingWords), findsWidgets);
      expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);
      heard.complete('Ship it after lunch.');
      await io(tester);
      await settle(tester);
      final answer = harness.backend.sent
          .lastWhere((m) => m.hasAnswerAsk())
          .answerAsk;
      expect(answer.seq.toInt(), 7);
      expect(answer.text, 'Ship it after lunch.');
      expect(answer.dismiss, isFalse);
      expect(activeVoice.value, isNull, reason: 'nothing left recording');
    });

    testWidgets('leaving the card while recording stops it and keeps what '
        'was said for that card, never still recording', (tester) async {
      final heard = Completer<String>();
      final (harness, recorder) = await sayingOnStage(tester, heard);
      // Next.
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      await io(tester);
      await settle(tester);
      expect(onStage('Question 7'), findsNothing);
      expect(recorder.recordingInto, isNull);
      expect(activeVoice.value, isNull);
      expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);
      heard.complete('Not before Friday.');
      // Back at it, its words are in its field.
      await tester.sendKeyEvent(LogicalKeyboardKey.keyK);
      await io(tester);
      await settle(tester);
      expect(onStage('Question 7'), findsOneWidget);
      expect(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.text('Not before Friday.'),
        ),
        findsOneWidget,
      );
    });

    group('a file over the stage', () {
      Finder viewerOf(String path) => find.byWidgetPredicate(
        (widget) => widget is StageViewer && widget.path == path,
      );
      final close = find.byWidgetPredicate(
        (widget) => widget is GlyphButton && widget.label == 'Close',
      );

      bool openOver(
        WidgetTester tester,
        String path, {
        ({String agentId, int seq})? review,
      }) => openOverStage(
        tester.element(find.byType(NeedsYouFocus)),
        path,
        review: review,
      );

      testWidgets('opens over the stage, and Esc, × or Back close it back to '
          'the same card, as it was, still in focus mode', (tester) async {
        debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
        addTearDown(() => debugDefaultTargetPlatformOverride = null);
        await show(tester);
        await focusKey(tester);
        expect(onStage('Question 7'), findsOneWidget);
        final field = find.descendant(
          of: find.byType(FocusStage),
          matching: find.byType(EditableText),
        );
        await tester.enterText(field, 'Half a thought');
        await settle(tester);
        final closers = <Future<void> Function()>[
          () => tester.sendKeyEvent(LogicalKeyboardKey.escape),
          () => tester.tap(close),
          () => cmd(tester, LogicalKeyboardKey.bracketLeft),
        ];
        for (final closeIt in closers) {
          expect(openOver(tester, '/work/notes.md'), isTrue);
          await settle(tester);
          expect(viewerOf('/work/notes.md'), findsOneWidget);
          expect(find.text('notes.md'), findsOneWidget);
          await closeIt();
          await settle(tester);
          expect(viewerOf('/work/notes.md'), findsNothing);
          expect(find.byType(NeedsYouFocus), findsOneWidget);
          expect(onStage('Question 7'), findsOneWidget);
          expect(
            tester.widget<EditableText>(field).controller.text,
            'Half a thought',
          );
        }
      });

      testWidgets('a picture opened from a file over the stage goes on top, '
          'and Esc closes only it', (tester) async {
        await show(tester);
        await focusKey(tester);
        openOver(tester, '/work/notes.md');
        await settle(tester);
        openOver(tester, '/work/shot.png');
        await settle(tester);
        expect(viewerOf('/work/shot.png'), findsOneWidget);
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await settle(tester);
        expect(viewerOf('/work/shot.png'), findsNothing);
        expect(viewerOf('/work/notes.md'), findsOneWidget);
        await tester.sendKeyEvent(LogicalKeyboardKey.escape);
        await settle(tester);
        expect(viewerOf('/work/notes.md'), findsNothing);
        expect(onStage('Question 7'), findsOneWidget);
      });

      testWidgets('moving to another card closes what was over the stage', (
        tester,
      ) async {
        await show(tester);
        await focusKey(tester);
        openOver(tester, '/work/notes.md');
        await settle(tester);
        final session = tester
            .widget<FocusStage>(find.byType(FocusStage))
            .session;
        session.next();
        await settle(tester);
        expect(viewerOf('/work/notes.md'), findsNothing);
        expect(onStage('Question 1'), findsOneWidget);
      });

      testWidgets("a file under review shows its request's answer under it, "
          'which answers that request', (tester) async {
        final harness = await show(tester);
        await focusKey(tester);
        openOver(tester, '/work/plan.md', review: (agentId: 'mista', seq: 7));
        await settle(tester);
        final approve = find.descendant(
          of: viewerOf('/work/plan.md'),
          matching: find.text('Approve'),
        );
        expect(approve, findsOneWidget);
        await tester.tap(approve);
        await settle(tester);
        final answer = harness.backend.sent
            .lastWhere((m) => m.hasAnswerAsk())
            .answerAsk;
        expect(answer.seq.toInt(), 7);
        expect(answer.dismiss, isFalse);
      });

      testWidgets('outside focus mode nothing opens over a stage', (
        tester,
      ) async {
        await show(tester);
        expect(
          openOverStage(tester.element(find.byType(FocusModeLayer)), '/w/a.md'),
          isFalse,
        );
      });
    });

    testWidgets("a reply keeps the card on the stage, its agent's answer "
        'coming under it, answerable again', (tester) async {
      final harness = await show(tester);
      await focusKey(tester);
      expect(onStage('Question 7'), findsOneWidget);
      await tester.enterText(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.byType(EditableText),
        ),
        'Which branch?',
      );
      await settle(tester);
      // The words don't turn Approve into anything else: Reply is the
      // field's own button.
      expect(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.text('Submit'),
        ),
        findsNothing,
      );
      await tester.tap(
        find.descendant(
          of: find.byKey(const ValueKey('focus-dock')),
          matching: find.text('Reply'),
        ),
      );
      await settle(tester);
      final reply = harness.backend.sent
          .lastWhere((m) => m.hasAnswerAsk())
          .answerAsk;
      expect(reply.seq.toInt(), 7);
      expect(reply.reply, isTrue);
      // Accepted: the question closed as a reply, its agent's turn.
      harness.backend.entriesById['mista/7'] = _ask(7, 5)
        ..askPerson.state = AskPersonState.ASK_PERSON_STATE_ANSWERED
        ..askPerson.replied = true
        ..askPerson.answer = 'Which branch?';
      await harness.apply(
        tester,
        _waiting(june: [1, 2])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1',
      );
      await settle(tester);
      expect(onStage('Question 7'), findsOneWidget);
      expect(onStage('Replied'), findsWidgets);
      // Its agent answers: it waits again, where the person is.
      harness.backend.entriesById['mista/7'] = _ask(7, 5, revision: 1)
        ..askPerson.thread.addAll([
          AskThreadMessage(text: 'Which branch?'),
          AskThreadMessage(text: 'main.', fromAgent: true),
        ]);
      await harness.apply(
        tester,
        _waiting(june: [1, 2], mista: [7])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1'
          ..agents.last.waitingVersions[Int64(7)] = Int64(2),
      );
      await settle(tester);
      expect(onStage('Question 7'), findsOneWidget);
      expect(onStage('main.'), findsOneWidget);
      expect(onStage('Replied'), findsNothing);
      await tester.pump(focusChangeGuard);
      await tester.tap(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.text('Approve'),
        ),
      );
      await settle(tester);
      final approved = harness.backend.sent
          .lastWhere((m) => m.hasAnswerAsk())
          .answerAsk;
      expect(approved.seq.toInt(), 7);
      expect(approved.reply, isFalse);
    });

    testWidgets("after a reply the stage's foot says whose answer it waits "
        'for, with Next; Next puts it under Replied at the queue\'s foot, '
        'which shows it again; with nothing left, who is still to answer', (
      tester,
    ) async {
      final harness = await show(tester);
      await focusKey(tester);
      expect(onStage('Question 7'), findsOneWidget);
      await tester.enterText(
        find.descendant(
          of: find.byType(FocusStage),
          matching: find.byType(EditableText),
        ),
        'Which branch?',
      );
      await settle(tester);
      await tester.tap(
        find.descendant(
          of: find.byKey(const ValueKey('focus-dock')),
          matching: find.text('Reply'),
        ),
      );
      await settle(tester);
      harness.backend.entriesById['mista/7'] = _ask(7, 5)
        ..askPerson.state = AskPersonState.ASK_PERSON_STATE_ANSWERED
        ..askPerson.replied = true
        ..askPerson.awaitsAgent = true
        ..askPerson.answer = 'Which branch?';
      Workspace replied({List<int> june = const [1, 2], bool working = false}) {
        final workspace = _waiting(june: june)
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1';
        workspace.agents.last
          ..repliedSeqs.add(Int64(7))
          ..status = working
              ? AgentStatus.AGENT_STATUS_WORKING
              : AgentStatus.AGENT_STATUS_IDLE;
        return workspace;
      }

      await harness.apply(tester, replied());
      await settle(tester);
      final foot = find.byKey(const ValueKey('focus-ended'));
      Finder inFoot(String text) =>
          find.descendant(of: foot, matching: find.text(text));
      expect(onStage('Question 7'), findsOneWidget);
      expect(inFoot("Waiting for Mista's answer."), findsOneWidget);
      expect(find.byKey(const ValueKey('focus-dock')), findsNothing);
      // In the queue, under Replied rather than among what waits.
      final queue = find.byType(FocusQueue);
      final row = find.descendant(
        of: queue,
        matching: find.byKey(const ValueKey('replied/agent:mista/7')),
      );
      expect(
        find.descendant(
          of: find.byKey(const ValueKey('focus-replied')),
          matching: find.text('Replied'),
        ),
        findsOneWidget,
      );
      expect(row, findsOneWidget);
      expect(
        find.descendant(
          of: row,
          matching: find.text("Waiting for Mista's answer"),
        ),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: queue,
          matching: find.byKey(const ValueKey('agent:mista/7')),
        ),
        findsNothing,
      );
      expect(
        tester.getTopLeft(row).dy,
        greaterThan(
          tester
              .getTopLeft(
                find.descendant(
                  of: queue,
                  matching: find.byKey(const ValueKey('agent:june/1')),
                ),
              )
              .dy,
        ),
      );

      // Next: on to what waits; it stays under Replied.
      await tester.tap(inFoot('Next'));
      await settle(tester);
      expect(onStage('Question 7'), findsNothing);
      expect(row, findsOneWidget);

      // A click shows it again, with its agent now at work on the reply.
      await tester.tap(row);
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 500));
      await harness.apply(tester, replied(working: true));
      await tester.pump(const Duration(milliseconds: 500));
      expect(onStage('Question 7'), findsOneWidget);
      expect(inFoot('Mista is answering…'), findsOneWidget);

      // Nothing else waits: Next leaves nothing, which says who is still
      // to answer.
      await harness.apply(tester, replied(june: const []));
      await tester.pump();
      await tester.tap(inFoot('Next'));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 500));
      expect(onStage('Nothing needs you.'), findsOneWidget);
      expect(onStage('Waiting for Mista to answer.'), findsOneWidget);
    });

    testWidgets("a card that keeps its own field leaves its row to the "
        "stage's foot: Keep it awake answers from there, drawn once", (
      tester,
    ) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final harness = Harness(
        _waiting()
          ..keepAwake = KeepAwake(available: true, laptop: true, ask: true),
      );
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      final dock = find.byKey(const ValueKey('focus-dock'));
      expect(
        find.descendant(of: dock, matching: find.text('Let it sleep')),
        findsOneWidget,
      );
      expect(onStage('Keep it awake'), findsOneWidget, reason: 'only docked');
      await tester.tap(
        find.descendant(of: dock, matching: find.text('Keep it awake')),
      );
      await settle(tester);
      expect(harness.last.setKeepAwake.on, isTrue);
    });

    testWidgets('an app access proposal on the stage: its comment in the '
        "dock, Approve off while words are typed, and Reply sends them", (
      tester,
    ) async {
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      final harness = Harness(
        Workspace(
          agents: [
            Agent(
              id: 'rivet',
              name: 'Rivet',
              role: 'Admin',
              color: 'blue',
              waitingSeqs: [Int64(3)],
            ),
          ],
          apps: [
            AppInfo(
              id: 'charts',
              name: 'Charts',
              tier: AppTier.APP_TIER_CLAKTORY,
              publisher: 'claktory',
            ),
          ],
          appsAvailable: true,
        ),
      );
      harness.backend.entriesById['rivet/3'] = Entry(
        seq: Int64(3),
        timestampMs: Int64(_base.millisecondsSinceEpoch),
        appAccess: AppAccessProposal(
          id: 'x1',
          appId: 'charts',
          appName: 'Charts',
          sources: [
            AppDataSource(
              id: 'activity',
              label: 'Activity',
              kind: AppDataKind.APP_DATA_KIND_ACTIVITY,
            ),
          ],
          reason: 'You asked for a chart.',
          state: AppGrantState.APP_GRANT_STATE_PENDING,
          digest: 'd-1',
          publisher: 'claktory',
          tier: AppTier.APP_TIER_CLAKTORY,
        ),
      );
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      final dock = find.byKey(const ValueKey('focus-dock'));
      Finder inDock(String text) =>
          find.descendant(of: dock, matching: find.text(text));
      expect(inDock('Approve'), findsOneWidget);
      expect(onStage('Approve'), findsOneWidget, reason: 'only docked');
      await tester.enterText(
        find.descendant(of: dock, matching: find.byType(EditableText)),
        'Only this week.',
      );
      await settle(tester);
      expect(
        tester
            .widget<Button>(
              find.descendant(
                of: dock,
                matching: find.widgetWithText(Button, 'Approve'),
              ),
            )
            .onPressed,
        isNull,
      );
      expect(
        inDock("Approve can't take words here. Reply sends them."),
        findsOneWidget,
      );
      await tester.tap(inDock('Reply'));
      await settle(tester);
      final decide = harness.last.decideAppAccess;
      expect(decide.reply, isTrue);
      expect(decide.approve, isFalse);
      expect(decide.comment, 'Only this week.');
    });

    testWidgets('the request stands alone on the stage, its answer pinned at '
        "the stage's foot however long it is", (tester) async {
      final harness = await show(tester);
      // A long talk on it: the card runs well past the stage.
      harness.backend.entriesById['mista/7'] = _ask(7, 5)
        ..askPerson.thread.addAll([
          for (var i = 0; i < 40; i++)
            AskThreadMessage(text: 'Turn $i', fromAgent: i.isOdd),
        ]);
      await focusKey(tester);
      expect(onStage('Question 7'), findsOneWidget);
      // The header says whose it is: no frame's line saying it again.
      expect(onStage('Mista needs your answer'), findsNothing);
      final dock = find.byKey(const ValueKey('focus-dock'));
      final approve = find.descendant(of: dock, matching: find.text('Approve'));
      final window = tester.view.physicalSize / tester.view.devicePixelRatio;
      final at = tester.getCenter(approve);
      expect(at.dy, lessThan(window.height));
      await tester.drag(onStage('Question 7'), const Offset(0, -2000));
      await settle(tester);
      expect(
        tester.getTopLeft(onStage('Question 7')).dy,
        lessThan(0),
        reason: 'scrolled away',
      );
      expect(tester.getCenter(approve), at);
      await tester.tap(approve);
      await settle(tester);
      expect(harness.last.answerAsk.seq.toInt(), 7);
    });

    testWidgets('the header says where the request is, "1 of 3", and ˄ ˅ move '
        'to the one before and after, a tooltip naming each and its key', (
      tester,
    ) async {
      await show(tester);
      await focusKey(tester);
      // Room for the test font's broad letters: the conversation hidden.
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC);
      await settle(tester);
      expect(onStage('1 of 3'), findsOneWidget);
      expect(onStage('Question 7'), findsOneWidget);
      final next = find.bySemanticsLabel('Next request, J');
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      addTearDown(mouse.removePointer);
      await mouse.addPointer(location: tester.getCenter(next));
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.text('Next · J'), findsOneWidget);
      await tester.tap(next);
      await settle(tester);
      expect(onStage('2 of 3'), findsOneWidget);
      expect(onStage('Question 1'), findsOneWidget);
      await tester.tap(find.bySemanticsLabel('Previous request, K'));
      await settle(tester);
      expect(onStage('Question 7'), findsOneWidget);
    });

    testWidgets("the header's actions turn to glyphs when the words don't fit "
        'beside who asks', (tester) async {
      await show(tester);
      await focusKey(tester);
      // Room for the test font's broad letters: the conversation hidden.
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC);
      await settle(tester);
      expect(find.text('Go to conversation'), findsOneWidget);
      // A narrow window at a large text size: glyphs, named to VoiceOver.
      tester.view.physicalSize = const Size(820, 900);
      tester.platformDispatcher.textScaleFactorTestValue = 1.6;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await settle(tester);
      expect(tester.takeException(), isNull);
      expect(find.text('Go to conversation'), findsNothing);
      expect(find.bySemanticsLabel('Go to conversation'), findsOneWidget);
      expect(find.bySemanticsLabel('Conversation'), findsOneWidget);
      expect(find.text('Done'), findsOneWidget);
    });

    testWidgets('the list and the conversation are toggles this device keeps: '
        'the list glyph or ⌃⌘S hides the list, its Done moving to the header; '
        "the conversation follows its setting for each kind, reviews' apart", (
      tester,
    ) async {
      final harness = await show(tester);
      harness.backend.entriesById['june/1'] = _ask(1, 30)
        ..askPerson.reviewPath = '/w/plan.md';
      await focusKey(tester);
      final queue = find.byType(FocusQueue);
      final conversation = find.byType(FocusContext);
      SetFocusLayout sent() => harness.backend.sent
          .lastWhere((m) => m.hasSetFocusLayout())
          .setFocusLayout;

      expect(queue, findsOneWidget);
      expect(onStage('Question 7'), findsOneWidget);
      expect(conversation, findsOneWidget);
      await tester.tap(find.bySemanticsLabel('Hide list'));
      await settle(tester);
      expect(sent().showList, isFalse);
      expect(sent().hasShowConversation(), isFalse);
      expect(queue, findsNothing);
      expect(onStage('Done'), findsOneWidget, reason: "the queue's way out");
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyS);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await settle(tester);
      expect(sent().showList, isTrue);
      expect(queue, findsOneWidget);

      // The Conversation toggle, its tooltip naming whose.
      final toggle = find.descendant(
        of: find.byType(FocusStage),
        matching: find.bySemanticsLabel('Conversation'),
      );
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      addTearDown(mouse.removePointer);
      await mouse.addPointer(location: tester.getCenter(toggle));
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.text("Hide Mista's conversation · ⇧⌘C"), findsOneWidget);
      await tester.tap(toggle);
      await settle(tester);
      expect(sent().showConversation, isFalse);
      expect(sent().hasShowReviewConversation(), isFalse);
      expect(conversation, findsNothing);

      // A review: hidden until asked for, and asking changes only reviews'.
      await tester.tap(
        find.descendant(of: queue, matching: find.text('Question 1')).first,
      );
      await settle(tester);
      expect(conversation, findsNothing);
      await tester.tap(toggle);
      await settle(tester);
      expect(sent().showReviewConversation, isTrue);
      expect(sent().hasShowConversation(), isFalse);
      expect(conversation, findsOneWidget);
      // Back on a request that isn't a review: still hidden.
      await tester.tap(
        find.descendant(of: queue, matching: find.text('Question 7')).first,
      );
      await settle(tester);
      expect(conversation, findsNothing);
      // ⇧⌘C, as its tooltip says.
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyC);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await settle(tester);
      expect(sent().showConversation, isTrue);
      expect(conversation, findsOneWidget);
    });

    testWidgets("the next request's file under review is fetched onto a "
        'device that keeps copies while the one before is read', (
      tester,
    ) async {
      final folder = Directory.systemTemp.createTempSync('kept-files');
      keepsFilesOf = (_) => true;
      fileCacheFolder = () async => folder.path;
      addTearDown(() {
        keepsFilesOf = (backend) => backend.target != null;
        FileCache.forgetAllInMemory();
        folder.deleteSync(recursive: true);
      });
      final harness = await show(tester);
      const path = '/w/plan.md';
      final text = '# Plan\n'.codeUnits;
      harness.backend
        ..files[path] = FileContent(
          path: path,
          mime: 'text/markdown',
          size: Int64(text.length),
          data: text,
          sha256: 'v1',
        )
        ..entriesById['june/1'] = (_ask(1, 30)..askPerson.reviewPath = path);
      await focusKey(tester);
      expect(onStage('Question 7'), findsOneWidget);
      bool kept() => folder
          .listSync(recursive: true)
          .any((file) => file is File && !file.path.endsWith('.part'));
      for (var i = 0; i < 20 && !kept(); i++) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 20)),
        );
        await tester.pump();
      }
      expect(
        harness.backend.sent
            .where((m) => m.hasReadFile())
            .map((m) => m.readFile.path),
        contains(path),
      );
      expect(kept(), isTrue);
    });

    testWidgets("a comment on the file under review goes to the agent who "
        "asked, not to the one selected behind the stage, and the stage "
        'stays on the review', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(
        _waiting(june: [1], mista: [7])..selectedAgentId = 'june',
      );
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      const path = '/w/plan.png';
      final data = await png(tester, 400, 200);
      harness.backend
        ..files[path] = FileContent(
          path: path,
          mime: 'image/png',
          size: Int64(data.length),
          data: data,
          sha256: 'v1',
        )
        ..entriesById['june/1'] = _ask(1, 30)
        ..entriesById['mista/7'] = (_ask(7, 5)..askPerson.reviewPath = path);
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 300)),
      );
      await settle(tester);
      final session = focusSessionOf(harness.backend)!;
      expect(session.current?.key, 'agent:mista/7');
      final stage = find.byType(FocusStage);
      final image = find.descendant(of: stage, matching: find.byType(RawImage));
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      addTearDown(mouse.removePointer);
      await mouse.addPointer(location: tester.getRect(image).center);
      await tester.pump();
      await tester.tap(
        find.descendant(
          of: find.byType(CommentPick),
          matching: find.text('Comment'),
        ),
      );
      await settle(tester);
      await tester.tapAt(tester.getRect(image).center);
      await settle(tester);
      await tester.enterText(
        find.descendant(
          of: find.byType(Commented),
          matching: find.byType(EditableText),
        ),
        'The second one is cut off.',
      );
      await tester.pump();
      await tester.tap(find.text('Comment').last);
      await settle(tester);
      final made = harness.backend.sent.lastWhere((m) => m.hasCreateThread());
      expect(made.createThread.agentId, 'mista');
      expect(made.createThread.path, path);
      expect(session.current?.key, 'agent:mista/7');
      expect(image, findsOneWidget);
    });

    testWidgets("⌘⌫ in an empty comment or an empty find is that field's: "
        'it never dismisses the review; with no field, it does', (
      tester,
    ) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(_waiting(june: [1], mista: [7]));
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      const path = '/w/plan.png';
      final data = await png(tester, 400, 200);
      harness.backend
        ..files[path] = FileContent(
          path: path,
          mime: 'image/png',
          size: Int64(data.length),
          data: data,
          sha256: 'v1',
        )
        ..entriesById['june/1'] = _ask(1, 30)
        ..entriesById['mista/7'] = (_ask(7, 5)..askPerson.reviewPath = path);
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 300)),
      );
      await settle(tester);
      final session = focusSessionOf(harness.backend)!;
      expect(session.current?.key, 'agent:mista/7');
      Iterable<AnswerAsk> answers() => harness.backend.sent
          .where((m) => m.hasAnswerAsk())
          .map((m) => m.answerAsk);

      final image = find.descendant(
        of: find.byType(FocusStage),
        matching: find.byType(RawImage),
      );
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      addTearDown(mouse.removePointer);
      await mouse.addPointer(location: tester.getRect(image).center);
      await tester.pump();
      await tester.tap(
        find.descendant(
          of: find.byType(CommentPick),
          matching: find.text('Comment'),
        ),
      );
      await settle(tester);
      await tester.tapAt(tester.getRect(image).center);
      await settle(tester);
      final composer = find.descendant(
        of: find.byType(Commented),
        matching: find.byType(EditableText),
      );
      await tester.tap(composer);
      await settle(tester);
      expect(tester.widget<EditableText>(composer).focusNode.hasFocus, isTrue);
      await cmd(tester, LogicalKeyboardKey.backspace);
      await settle(tester);
      expect(answers(), isEmpty);
      expect(composer, findsOneWidget);
      expect(session.current?.key, 'agent:mista/7');
      // The composer goes with Esc; the queue's find, empty.
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester);
      await cmd(tester, LogicalKeyboardKey.keyF);
      await settle(tester);
      final findField = find.descendant(
        of: find.byKey(const ValueKey('focus-find')),
        matching: find.byType(EditableText),
      );
      expect(tester.widget<EditableText>(findField).focusNode.hasFocus, isTrue);
      await cmd(tester, LogicalKeyboardKey.backspace);
      await settle(tester);
      expect(answers(), isEmpty);
      expect(session.current?.key, 'agent:mista/7');
      // Out of the find, no field has the keys: ⌘⌫ is the no.
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await settle(tester);
      await cmd(tester, LogicalKeyboardKey.backspace);
      await settle(tester);
      expect(answers().map((answer) => (answer.seq.toInt(), answer.dismiss)), [
        (7, true),
      ]);
    });

    testWidgets('⌘↩ again while the answer is on its way sends nothing, '
        'and nothing while its Claktory holds it', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = await show(tester);
      await focusKey(tester);
      final backend = harness.backend;
      final reply = Completer<void>();
      backend
        ..answerAfter = reply.future
        ..heldAs = (message) => message.hasAnswerAsk()
            ? AnswerHeld(
                id: 'h1',
                deliverAtMs: Int64(
                  DateTime.now()
                      .add(const Duration(seconds: 6))
                      .millisecondsSinceEpoch,
                ),
              )
            : null;
      final session = focusSessionOf(backend)!;
      final asked = session.current!.key;
      await cmd(tester, LogicalKeyboardKey.enter);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(backend.sent.where((m) => m.hasAnswerAsk()), hasLength(1));
      expect(session.answerable, isFalse);
      reply.complete();
      await settle(tester);
      backend.answerAfter = null;
      // Its Claktory hasn't said yet that the card stopped waiting.
      expect(session.current?.key, asked);
      await cmd(tester, LogicalKeyboardKey.enter);
      await settle(tester);
      expect(backend.sent.where((m) => m.hasAnswerAsk()), hasLength(1));
      // The hold runs out.
      await tester.pump(const Duration(seconds: 7));
    });

    testWidgets('a picture it asks to have reviewed fills the stage, across '
        'it', (tester) async {
      final harness = Harness(
        _waiting(june: [1], mista: [7])
          ..projects.add(Project(id: 'p1', name: 'Factory'))
          ..agents.first.projectId = 'p1',
      );
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      harness.backend.entriesById
        ..['june/1'] = _ask(1, 30)
        ..['mista/7'] = (_ask(7, 5)
          ..askPerson.reviewPath = '/w/plan.png'
          ..askPerson.thread.add(AskThreadMessage(text: 'See the top')));
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      final stage = find.byType(FocusStage);
      final file = find.descendant(
        of: stage,
        matching: find.byType(ReviewAnswering),
      );
      expect(file, findsOneWidget);
      expect(
        tester.getSize(file).width,
        tester.getSize(stage).width,
        reason: 'a picture takes the whole width',
      );
      // As the card's Review does: the talk it showed, for the answer.
      expect(reviewChosen('mista'), 7);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      await settle(tester);
      expect(
        find.descendant(of: stage, matching: find.byType(ReviewAnswering)),
        findsNothing,
      );
    });

    testWidgets('the wheel turned anywhere beside a document under '
        'review scrolls its text, as it does over the text', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(_waiting(mista: [7]));
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      const path = '/w/plan.md';
      final text = [
        '# Plan',
        for (var i = 0; i < 120; i++) '\nPart $i of the order.',
      ].join('\n').codeUnits;
      harness.backend
        ..files[path] = FileContent(
          path: path,
          mime: 'text/markdown',
          size: Int64(text.length),
          data: text,
          sha256: 'v1',
        )
        ..entriesById['mista/7'] = (_ask(7, 5)..askPerson.reviewPath = path);
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      final stage = find.byType(FocusStage);
      final scrollable = find
          .descendant(
            of: find.descendant(of: stage, matching: find.byType(TextViewer)),
            matching: find.byType(Scrollable),
          )
          .first;
      double scrolled() =>
          tester.state<ScrollableState>(scrollable).position.pixels;
      expect(scrolled(), 0);
      final column = tester.getRect(scrollable);
      final pointer = TestPointer(1, PointerDeviceKind.mouse);
      for (final at in [
        Offset(tester.getRect(stage).right - Space.l, column.center.dy),
        Offset(tester.getRect(stage).left + Space.l, column.center.dy),
      ]) {
        final before = scrolled();
        await tester.sendEventToBinding(pointer.hover(at));
        await tester.sendEventToBinding(pointer.scroll(const Offset(0, 120)));
        await settle(tester);
        expect(scrolled(), greaterThan(before), reason: '$at');
      }
      // Over the text, its own scroll takes it, once.
      final before = scrolled();
      await tester.sendEventToBinding(pointer.hover(column.center));
      await tester.sendEventToBinding(pointer.scroll(const Offset(0, 120)));
      await settle(tester);
      expect(scrolled(), before + 120);
    });

    Finder inStage(String text) => find.descendant(
      of: find.byType(FocusStage),
      matching: find.textContaining(text),
    );

    /// Mista's review of plan.md open in focus mode, reading "Leek and
    /// potato."; then the file rewritten to "Tomato basil." and its card
    /// marked so (revision 2), its re-read held by [holdRead].
    Future<Harness> reviewChanging(
      WidgetTester tester, {
      Future<void> Function(ReadFile request)? holdRead,
    }) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(_waiting(mista: [7]));
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      const path = '/w/plan.md';
      FileContent version(String words, String sha) {
        final text = '# Plan\n\n$words\n'.codeUnits;
        return FileContent(
          path: path,
          mime: 'text/markdown',
          size: Int64(text.length),
          data: text,
          sha256: sha,
        );
      }

      harness.backend.files[path] = version('Leek and potato.', 'v1');
      final ask = _ask(7, 5)
        ..askPerson.reviewPath = path
        ..askPerson.revision = 1;
      harness.backend.entriesById['mista/7'] = ask;
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      expect(inStage('Leek and potato.'), findsOneWidget);

      // The agent rewrites it; Claktory marks the card updated.
      harness.backend
        ..holdRead = holdRead
        ..files[path] = version('Tomato basil.', 'v2')
        ..entriesById['mista/7'] = (ask.deepCopy()..askPerson.revision = 2);
      final marked = _waiting(mista: [7]);
      marked.agents
          .firstWhere((agent) => agent.id == 'mista')
          .waitingVersions[Int64(7)] = Int64(
        2,
      );
      await harness.apply(tester, marked);
      await tester.pump();
      await tester.pump();
      expect(find.text('Updated'), findsOneWidget);
      await settle(tester);
      await tester.pump(focusChangeGuard);
      await settle(tester);
      return harness;
    }

    /// [reviewChanging] up to the card's change, its re-read held by
    /// [gate].
    Future<void> reviewChangingHeld(
      WidgetTester tester,
      Completer<void> gate, {
      bool hashed = true,
    }) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(_waiting(mista: [7]));
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      const path = '/w/plan.md';
      FileContent version(String words, String sha) {
        final text = '# Plan\n\n$words\n'.codeUnits;
        return FileContent(
          path: path,
          mime: 'text/markdown',
          size: Int64(text.length),
          data: text,
          sha256: hashed ? sha : '',
        );
      }

      harness.backend.files[path] = version('Leek and potato.', 'v1');
      final ask = _ask(7, 5)
        ..askPerson.reviewPath = path
        ..askPerson.revision = 1;
      harness.backend.entriesById['mista/7'] = ask;
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      await tester.pump(focusArriveGuard);
      expect(inStage('Leek and potato.'), findsOneWidget);
      harness.backend
        ..holdRead = ((request) =>
            request.path == path ? gate.future : Future.value())
        ..files[path] = version('Tomato basil.', 'v2')
        ..entriesById['mista/7'] = (ask.deepCopy()..askPerson.revision = 2);
      final marked = _waiting(mista: [7]);
      marked.agents
          .firstWhere((agent) => agent.id == 'mista')
          .waitingVersions[Int64(7)] = Int64(
        2,
      );
      await harness.apply(tester, marked);
      await tester.pump();
      await tester.pump();
      expect(find.text('Updated'), findsOneWidget);
      expect(inStage('Tomato basil.'), findsNothing);
    }

    int approved(Harness harness) => harness.backend.sent
        .lastWhere((m) => m.hasAnswerAsk())
        .answerAsk
        .revision;

    testWidgets('a document under review that changes, its card marked so, '
        'is read again on the stage, its yes waiting a moment; Approve then '
        'names the new version', (tester) async {
      final harness = await reviewChanging(tester);
      expect(inStage('Tomato basil.'), findsOneWidget);
      expect(inStage('Leek and potato.'), findsNothing);
      await cmd(tester, LogicalKeyboardKey.enter);
      await settle(tester);
      expect(approved(harness), 2);
    });

    testWidgets('until the changed file is read again, Approve names the '
        'version last shown, which Claktory refuses as changed', (
      tester,
    ) async {
      final gate = Completer<void>();
      final harness = await reviewChanging(
        tester,
        holdRead: (request) =>
            request.path == '/w/plan.md' ? gate.future : Future.value(),
      );
      expect(inStage('Tomato basil.'), findsNothing);
      await cmd(tester, LogicalKeyboardKey.enter);
      await settle(tester);
      expect(approved(harness), 1);
      gate.complete();
      await settle(tester);
    });

    for (final hashed in [true, false]) {
      testWidgets('a card marked as its file changed, the file read again a '
          'while later${hashed ? '' : ' with no hash said'}: Updated stays a '
          'moment once the new words show', (tester) async {
        final gate = Completer<void>();
        await reviewChangingHeld(tester, gate, hashed: hashed);
        // The read comes back well after the card changed.
        await tester.pump(const Duration(milliseconds: 700));
        gate.complete();
        await tester.pump();
        await tester.pump();
        await tester.pump();
        expect(inStage('Tomato basil.'), findsOneWidget);
        await tester.pump(const Duration(milliseconds: 600));
        expect(find.text('Updated'), findsOneWidget);
        await tester.pump(focusChangeGuard);
        await settle(tester);
        expect(find.text('Updated'), findsNothing);
      });
    }

    testWidgets('the file under review changing on the stage, its card not '
        'yet marked, its yes says Updated and waits a moment', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(_waiting(mista: [7]));
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      const path = '/w/plan.md';
      FileContent version(String words, String sha) {
        final text = '# Plan\n\n$words\n'.codeUnits;
        return FileContent(
          path: path,
          mime: 'text/markdown',
          size: Int64(text.length),
          data: text,
          sha256: sha,
        );
      }

      harness.backend.files[path] = version('Fig crumble.', 'v1');
      harness.backend.entriesById['mista/7'] = _ask(7, 5)
        ..askPerson.reviewPath = path
        ..askPerson.revision = 1;
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      await tester.pump(focusArriveGuard);
      expect(inStage('Fig crumble.'), findsOneWidget);
      expect(find.text('Updated'), findsNothing);

      harness.backend.files[path] = version('Plum crumble.', 'v2');
      harness.backend.fileChanged.value = FileChanged(path: path, sha256: 'v2');
      await settle(tester);
      expect(inStage('Plum crumble.'), findsOneWidget);
      expect(find.text('Updated'), findsOneWidget);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);
      await tester.pump(focusChangeGuard);
      await settle(tester);
      expect(find.text('Updated'), findsNothing);
      await cmd(tester, LogicalKeyboardKey.enter);
      await settle(tester);
      expect(approved(harness), 1);
    });

    testWidgets('the next request reviewing the same file names its own '
        'version, not the one before', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(_waiting(mista: [7, 8]));
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      const path = '/w/plan.md';
      final text = '# Plan\n\nLeek and potato.\n'.codeUnits;
      harness.backend.files[path] = FileContent(
        path: path,
        mime: 'text/markdown',
        size: Int64(text.length),
        data: text,
        sha256: 'v1',
      );
      final revisions = {7: 4, 8: 1};
      for (final MapEntry(key: seq, value: revision) in revisions.entries) {
        harness.backend.entriesById['mista/$seq'] = _ask(seq, seq)
          ..askPerson.reviewPath = path
          ..askPerson.revision = revision;
      }
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      await tester.pump(focusArriveGuard);
      final session = tester
          .widget<FocusStage>(find.byType(FocusStage))
          .session;
      final first = session.current!.seq;
      await cmd(tester, LogicalKeyboardKey.enter);
      await settle(tester);
      expect(approved(harness), revisions[first]);
      final second = first == 7 ? 8 : 7;
      harness.backend.workspace.apply(_waiting(mista: [second]));
      await settle(tester);
      expect(session.current!.seq, second);
      await tester.pump(focusArriveGuard);
      await settle(tester);
      await cmd(tester, LogicalKeyboardKey.enter);
      await settle(tester);
      expect(approved(harness), revisions[second]);
    });

    testWidgets("a file to review that doesn't open: the stage's Approve and "
        '⌘↩ wait until it does, the dock saying why; Dismiss goes now', (
      tester,
    ) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(_waiting(mista: [7]));
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      const path = '/w/plan.md';
      harness.backend.entriesById['mista/7'] = _ask(7, 5)
        ..askPerson.reviewPath = path;
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      await tester.pump();
      const line =
          "Can't open plan.md. You can approve once it opens, and reply or "
          'dismiss now.';
      final dock = find.byKey(const ValueKey('focus-dock'));
      expect(
        find.descendant(of: dock, matching: find.text(line)),
        findsOneWidget,
      );
      Button button(String label) => tester.widget<Button>(
        find.ancestor(
          of: find.descendant(of: dock, matching: find.text(label)),
          matching: find.byType(Button),
        ),
      );
      expect(button('Approve').onPressed, isNull);
      expect(button('Dismiss').onPressed, isNotNull);
      await tester.pump(focusChangeGuard);
      await cmd(tester, LogicalKeyboardKey.enter);
      await settle(tester);
      expect(harness.backend.sent.where((m) => m.hasAnswerAsk()), isEmpty);

      final text = '# Plan'.codeUnits;
      harness.backend.files[path] = FileContent(
        path: path,
        mime: 'text/markdown',
        size: Int64(text.length),
        data: text,
        sha256: 'v1',
      );
      await tester.pump(reviewFileCheckEvery);
      await settle(tester);
      await tester.pump();
      expect(
        find.descendant(of: dock, matching: find.text(line)),
        findsNothing,
      );
      expect(button('Approve').onPressed, isNotNull);
      await cmd(tester, LogicalKeyboardKey.enter);
      await settle(tester);
      final answer = harness.backend.sent.lastWhere((m) => m.hasAnswerAsk());
      expect(answer.answerAsk.dismiss, isFalse);
    });

    testWidgets('a document to review fills the stage: the request a strip '
        'above it, its text at a reading measure, no Review; Show all opens '
        "the card, the person's comments counted in the strip and the dock, "
        'and ⌘↩ answers it folded', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(_waiting(mista: [7]));
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      const path = '/w/plan.md';
      final text = '# Plan\n\nFirst the order.\n'.codeUnits;
      harness.backend.files[path] = FileContent(
        path: path,
        mime: 'text/markdown',
        size: Int64(text.length),
        data: text,
        sha256: 'v1',
      );
      final ask = _ask(7, 5)
        ..askPerson.reviewPath = path
        ..askPerson.body = 'About 300 words up top.\n\nMock-ups in each part.';
      harness.backend.entriesById['mista/7'] = ask;
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      final stage = find.byType(FocusStage);
      Finder inStage(Finder finder) =>
          find.descendant(of: stage, matching: finder);
      expect(inStage(find.text('Question 7')).hitTestable(), findsOneWidget);
      expect(
        inStage(find.text('About 300 words up top.')).hitTestable(),
        findsOneWidget,
      );
      expect(inStage(find.text('Mock-ups in each part.')), findsNothing);
      expect(inStage(find.text('plan.md')), findsOneWidget);
      // The file's open: the card has no Review, folded or not.
      expect(
        find.descendant(
          of: stage,
          matching: find.text('Review', skipOffstage: false),
          skipOffstage: false,
        ),
        findsNothing,
      );
      expect(
        tester.getSize(inStage(find.byType(ReviewAnswering))).width,
        focusReadingWidth + 2 * Space.l,
      );

      // The person's comments to Mista since it asked: the agent's and
      // another agent's don't count.
      final since = ask.timestampMs + 1000;
      harness.backend.threads.apply(
        ThreadList(
          path: path,
          versionSha256: 'v1',
          threads: [
            Thread(
              id: 't-1',
              agentId: 'mista',
              path: path,
              comments: [
                ThreadComment(id: 'c-1', body: 'Move this', createdMs: since),
                ThreadComment(
                  id: 'c-2',
                  authorAgentId: 'mista',
                  body: 'Moved',
                  createdMs: since,
                ),
                ThreadComment(
                  id: 'c-3',
                  body: 'Thanks',
                  createdMs: since,
                  draft: true,
                ),
              ],
            ),
            Thread(
              id: 't-2',
              agentId: 'june',
              path: path,
              comments: [
                ThreadComment(id: 'c-4', body: 'Yours?', createdMs: since),
              ],
            ),
            Thread(
              id: 't-3',
              agentId: 'mista',
              path: path,
              comments: [
                ThreadComment(
                  id: 'c-5',
                  body: 'Before it asked',
                  createdMs: ask.timestampMs - 1000,
                ),
              ],
            ),
          ],
        ),
      );
      await settle(tester);
      expect(inStage(find.text('plan.md · 2 comments')), findsOneWidget);
      expect(
        inStage(find.text('Your 2 comments on the file go too.')),
        findsOneWidget,
      );

      await tester.tap(inStage(find.text('Show all')));
      await settle(tester);
      expect(
        inStage(find.text('Mock-ups in each part.')).hitTestable(),
        findsOneWidget,
      );
      await tester.tap(inStage(find.text('Show less')));
      await settle(tester);
      expect(inStage(find.text('Mock-ups in each part.')), findsNothing);

      await cmd(tester, LogicalKeyboardKey.enter);
      await settle(tester);
      final sent = harness.backend.sent
          .lastWhere((m) => m.hasAnswerAsk())
          .answerAsk;
      expect(sent.seq.toInt(), 7);
      expect(sent.dismiss, isFalse);
    });

    testWidgets('a file its agent opens expanded while focus mode is on '
        'waits behind it: focus mode still takes clicks', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = Harness(
        _waiting(june: [1], mista: [7])..selectedAgentId = 'mista',
      );
      tester.view.physicalSize = const Size(1440, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      harness.backend.entriesById
        ..['june/1'] = _ask(1, 30)
        ..['mista/7'] = _ask(7, 5);
      await harness.show(tester);
      await settle(tester);
      await focusKey(tester);
      final opened = harness.backend.workspace.workspace.deepCopy();
      final mista = opened.agents.firstWhere((agent) => agent.id == 'mista');
      final file = open(layoutOf(mista), '/w/round6.png');
      mista
        ..layout = file.root
        ..layoutFocus = file.paneId;
      harness.backend.workspace.apply(opened);
      await settle(tester);
      await tester.pump(const Duration(seconds: 1));
      expect(onStage('Question 7').hitTestable(), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyJ);
      await settle(tester);
      await tester.tap(onStage('Question 1'));
      await settle(tester);
      // Out of focus mode, the file is there, expanded.
      await focusKey(tester);
      await tester.pump(const Duration(seconds: 1));
      expect(find.text('Back to Mista').hitTestable(), findsOneWidget);
    });

    testWidgets("a platform's review that answers the card takes the stage "
        "under the request's strip: no card, no second bar, and ⌘↩ is its "
        'answer; Show all opens the request over the page, a tap beside it '
        'closing it without reaching the page', (tester) async {
      final harness = Harness(_waiting(mista: [7]));
      tester.view.physicalSize = const Size(1200, 900);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
      addTearDown(forgetReviewChoices);
      harness.backend.entriesById['mista/7'] = _ask(7, 5)
        ..askPerson.reviewPath = '/w/plan.pdf'
        ..askPerson.body = 'Pages 2 and 3.\n\nMark what to cut.';
      final session = FocusSession(harness.backend);
      addTearDown(session.dispose);
      final did = <String>[];
      await harness.show(
        tester,
        home: FocusKeys(
          session: session,
          leave: () {},
          child: FocusStage(
            session: session,
            leave: () {},
            reviewBody: (context, item, card) => FocusReviewBody(
              Builder(
                builder: (context) {
                  // Its own bar publishes the card's answer.
                  AnswerDock.of(context)!.answer.value = CardAnswer(
                    docked: false,
                    yes: 'Approve',
                    no: 'Dismiss',
                    onYes: () async => did.add('yes with drawings'),
                    onNo: (reason) async => did.add('no $reason'),
                  );
                  return GestureDetector(
                    behavior: HitTestBehavior.opaque,
                    onTap: () => did.add('page'),
                    child: const Center(child: Text('Document host')),
                  );
                },
              ),
              answers: true,
            ),
          ),
        ),
      );
      await settle(tester);
      expect(find.text('Document host'), findsOneWidget);
      expect(find.byType(NeedsYouCard), findsNothing);
      expect(find.text('⌘↩'), findsNothing, reason: 'the stage draws no bar');
      expect(find.text('Question 7'), findsOneWidget);
      expect(find.text('Pages 2 and 3.'), findsOneWidget);
      expect(find.text('plan.pdf'), findsOneWidget);
      expect(find.text('Mark what to cut.'), findsNothing);

      await tester.tap(find.text('Show all'));
      await settle(tester);
      expect(find.text('Mark what to cut.').hitTestable(), findsOneWidget);
      final page = tester.getRect(find.byType(Stack).last);
      await tester.tapAt(page.bottomCenter - const Offset(0, 40));
      await settle(tester);
      expect(find.text('Mark what to cut.'), findsNothing);
      expect(did, isEmpty, reason: 'the tap closed it, and only that');
      await tester.tapAt(page.bottomCenter - const Offset(0, 40));
      expect(did, ['page']);

      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, ['page', 'yes with drawings']);
    });

    testWidgets('a card changed by its agent takes no ⌘↩ for a moment, and '
        'its yes says Updated', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      addTearDown(() => debugDefaultTargetPlatformOverride = null);
      final harness = await show(tester);
      await focusKey(tester);
      final (did, _) = await publish(tester);
      final session = tester
          .widget<FocusStage>(find.byType(FocusStage))
          .session;
      harness.backend.entriesById['mista/7'] = _ask(7, 5, revision: 1);
      NeedsYouEntries.of(harness.backend).fetch(session.current!);
      await tester.pump();
      await tester.pump();
      expect(find.text('Updated'), findsOneWidget);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, isEmpty);
      await tester.pump(focusChangeGuard);
      await tester.pump();
      expect(find.text('Updated'), findsNothing);
      await cmd(tester, LogicalKeyboardKey.enter);
      expect(did, ['yes']);
    });
  });
}

class _Say implements DictationHold {
  final did = <String>[];

  @override
  Future<void> holdStart() async => did.add('start');

  @override
  void holdEnd() => did.add('end');
}
