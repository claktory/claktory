import 'dart:async';

import 'package:factory_app/android/background_connection.dart';
import 'package:factory_app/android/send_keepalive.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:flutter_test/flutter_test.dart';

import '../harness.dart';
import 'support/channel_fakes.dart';

class _Sending extends RecordingBackend {
  final toAgent = Completer<void>();
  final toChat = Completer<void>();

  @override
  Future<void> sendMessage(
    String agentId,
    String text, {
    String clientId = '',
    List<Attachment> attachments = const [],
    bool voice = false,
    int checklistItem = 0,
    String checklistAgentId = '',
  }) => toAgent.future;

  @override
  Future<void> sendChatMessage(
    String chatId,
    String text, {
    String clientId = '',
    List<Attachment> attachments = const [],
    bool voice = false,
  }) => toChat.future;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  ({_Sending backend, ChannelScript channel}) start(
    List<ChannelReply> replies,
  ) {
    final channel = ChannelScript('factory/sending', replies);
    addTearDown(() {
      try {
        channel.assertDone();
      } finally {
        channel.dispose();
      }
    });
    final backend = _Sending()
      ..workspace.apply(
        Workspace(
          agents: [Agent(id: 'rivet', name: 'Rivet')],
          chats: [Chat(id: 'trip', title: 'Trip plan')],
        ),
      );
    addTearDown(backend.close);
    final reporter = SendReporter(
      backend,
      sending: AndroidSending(android: true),
    );
    addTearDown(reporter.dispose);
    return (backend: backend, channel: channel);
  }

  ChannelReply pending(int count, String to) => ChannelReply(
    'pending',
    arguments: {'count': count, 'to': to},
    result: true,
  );

  test('a message is pending from its Send until the Claktory has it, '
      'named by where it goes', () async {
    final (:backend, :channel) = start([pending(1, 'Rivet'), pending(0, '')]);
    backend.outbox.send('rivet', 'Hello');
    await pumpEventQueue();
    expect(channel.calls, hasLength(1));
    backend.toAgent.complete();
    await pumpEventQueue();
    expect(channel.calls, hasLength(2));
  });

  test('sends to two places are pending together, with no one place '
      'named', () async {
    final (:backend, :channel) = start([
      pending(1, 'Rivet'),
      pending(2, ''),
      pending(1, 'Trip plan'),
      pending(0, ''),
    ]);
    backend.outbox.send('rivet', 'Hello');
    backend.chatOutbox.send('trip', 'And the hotel?');
    await pumpEventQueue();
    backend.toAgent.complete();
    await pumpEventQueue();
    backend.toChat.complete();
    await pumpEventQueue();
    expect(channel.calls, hasLength(4));
  });

  test('work held outside the outboxes, such as a recording on its way, '
      'is pending too, by count alone', () async {
    final (:backend, :channel) = start([pending(1, ''), pending(0, '')]);
    final delivered = Completer<void>();
    final held = backend.holding(() => delivered.future);
    await pumpEventQueue();
    delivered.complete();
    await held;
    await pumpEventQueue();
    expect(channel.calls, hasLength(2));
  });

  test("each Claktory's Android connection reports its sends", () async {
    final channel = ChannelScript('factory/sending', [
      pending(1, 'Rivet'),
      pending(0, ''),
    ]);
    addTearDown(channel.dispose);
    final backend = _Sending()
      ..workspace.apply(
        Workspace(
          agents: [Agent(id: 'rivet', name: 'Rivet')],
        ),
      );
    addTearDown(backend.close);
    final connection = AndroidBackgroundConnection(backend);
    backend.outbox.send('rivet', 'Hello');
    await pumpEventQueue();
    connection.dispose();
    await pumpEventQueue();
    channel.assertDone();
  });

  test('nothing is told while nothing has been sent', () async {
    final (backend: _, :channel) = start(const []);
    await pumpEventQueue();
    expect(channel.calls, isEmpty);
  });
}
