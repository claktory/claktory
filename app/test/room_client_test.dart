import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:factory_app/backend.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/rooms/room_client.dart';
import 'package:factory_app/state.dart';
import 'package:flutter_test/flutter_test.dart';

import 'network_test.dart' show until;
import 'tunnel_test.dart' show FakeTunnel, FakeTunnels;

/// The person's own Claktory: answers LinkRequest with the frame it was
/// given back reversed, acks a follow and then sends what [onFollow] says.
class _Carrier {
  late final HttpServer server;
  final asked = <ClientMessage>[];
  late WebSocket socket;
  void Function(ClientMessage follow)? onFollow;

  Future<void> start() async {
    server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((request) async {
      socket = await WebSocketTransformer.upgrade(request);
      socket.listen((frame) {
        final message = ClientMessage.fromBuffer(frame as List<int>);
        if (message.hasHello()) {
          send(
            ServerMessage(
              replyTo: message.id,
              welcome: Welcome(serverVersion: 'test'),
            ),
          );
          return;
        }
        asked.add(message);
        if (message.hasLinkRequest()) {
          send(
            ServerMessage(
              replyTo: message.id,
              linkResponse: LinkResponse(
                frame: message.linkRequest.frame.reversed.toList(),
              ),
            ),
          );
          return;
        }
        send(ServerMessage(replyTo: message.id, ack: Ack()));
        if (message.hasLinkFollow()) onFollow?.call(message);
      });
    });
  }

  void send(ServerMessage message) => socket.add(message.writeToBuffer());

  Future<void> close() => server.close(force: true);
}

Future<(Backend, _Carrier)> _connected() async {
  final carrier = _Carrier();
  await carrier.start();
  final backend = Backend(
    workspace: WorkspaceStore(),
    transcript: TranscriptStore(),
    explorer: ExplorerStore(),
    extensionView: ExtensionViewStore(),
    tunnels: FakeTunnels(FakeTunnel(0)),
    localEndpoint: 'ws://127.0.0.1:${carrier.server.port}',
  );
  unawaited(backend.run());
  await until(() => backend.connected.value);
  addTearDown(() async {
    await backend.close();
    await carrier.close();
  });
  return (backend, carrier);
}

/// Opens frame n as `{"n":n,"frame":…}`, or refuses the frame `[0]`.
class _Sealed implements SealedRequest {
  _Sealed(this.method, this.body);

  final String method;
  final String body;

  @override
  List<int> get frame => utf8.encode('$method $body');

  @override
  String open(List<int> frame) {
    final frameNo = _next++;
    if (frame.length == 1 && frame.single == 0) {
      throw const RoomRefusal('bad_answer');
    }
    if (disposed) throw const RoomRefusal('bad_answer');
    final text = utf8.decode(frame);
    if (text == 'end') return '{"end":true}';
    if (text == 'not the end') return '{"room":"r1","end":true}';
    return jsonEncode({'n': frameNo, 'frame': text});
  }

  var disposed = false;
  var _next = 0;

  @override
  void dispose() => disposed = true;
}

class _FakeCarrier implements RoomCarrier {
  final asked = <(String, String)>[];
  final follows = <StreamController<List<int>>>[];

  @override
  Future<List<int>> request(String target, List<int> frame) async {
    asked.add((target, utf8.decode(frame)));
    return utf8.encode('answer');
  }

  @override
  RoomCarried follow(String target, List<int> frame) {
    asked.add((target, utf8.decode(frame)));
    final frames = StreamController<List<int>>();
    follows.add(frames);
    return RoomCarried(frames.stream, frames.close);
  }
}

void main() {
  test('a room call is signed for the host, carried, and its answer opened '
      'as frame 0', () async {
    final carrier = _FakeCarrier();
    final link = CarriedRoomLink(
      host: 'h0st',
      sign: _Sealed.new,
      carrier: carrier,
    );
    final answer = await link.call('room.read', {'room': 'r1'});
    expect(carrier.asked.single, ('h0st', 'room.read {"room":"r1"}'));
    expect(answer, {'n': 0, 'frame': 'answer'});
  });

  test("a follow's frames open in the order they came, numbered from 0; "
      "one that doesn't open ends it with its refusal", () async {
    final carrier = _FakeCarrier();
    final link = CarriedRoomLink(
      host: 'h0st',
      sign: _Sealed.new,
      carrier: carrier,
    );
    final follow = link.follow('*');
    final got = <Object>[];
    final done = Completer<void>();
    follow.frames.listen(got.add, onError: got.add, onDone: done.complete);
    await until(() => carrier.follows.isNotEmpty);
    expect(carrier.asked.single, ('h0st', 'room.follow {"rooms":"*"}'));
    carrier.follows.single
      ..add(utf8.encode('a'))
      ..add(utf8.encode('b'))
      ..add(const [0])
      ..add(utf8.encode('after'));
    await done.future;
    expect(got, [
      {'n': 0, 'frame': 'a'},
      {'n': 1, 'frame': 'b'},
      isA<RoomRefusal>().having((r) => r.code, 'code', 'bad_answer'),
    ]);
  });

  test("the host's last frame ends a follow cleanly, and its seal key goes "
      'with it', () async {
    final carrier = _FakeCarrier();
    final signed = <_Sealed>[];
    final link = CarriedRoomLink(
      host: 'h0st',
      sign: (method, body) {
        final sealed = _Sealed(method, body);
        signed.add(sealed);
        return sealed;
      },
      carrier: carrier,
    );
    await link.call('room.list', {});
    expect(signed.single.disposed, isTrue);

    final got = <Object>[];
    final done = Completer<void>();
    link
        .follow('*')
        .frames
        .listen(got.add, onError: got.add, onDone: done.complete);
    await until(() => carrier.follows.isNotEmpty);
    carrier.follows.single
      ..add(utf8.encode('a'))
      ..add(utf8.encode('not the end'))
      ..add(utf8.encode('end'));
    await done.future;
    expect(got, [
      {'n': 0, 'frame': 'a'},
      {'room': 'r1', 'end': true},
    ]);
    expect(signed.last.disposed, isTrue);
  });

  test('a follow the carrier ends reads as unreachable', () async {
    final carrier = _FakeCarrier();
    final link = CarriedRoomLink(
      host: 'h0st',
      sign: _Sealed.new,
      carrier: carrier,
    );
    final errors = <Object>[];
    final done = Completer<void>();
    link
        .follow('*')
        .frames
        .listen((_) {}, onError: errors.add, onDone: done.complete);
    await until(() => carrier.follows.isNotEmpty);
    await carrier.follows.single.close();
    await done.future;
    expect(errors.single, isA<RoomRefusal>());
    expect((errors.single as RoomRefusal).code, RoomRefusal.unreachable);
  });

  test("the Claktory carries a request and a follow: the follow's own frames "
      'in order, another follow\'s left out, until LinkClosed', () async {
    final (backend, far) = await _connected();
    expect(await backend.linkRequest('t', [1, 2, 3]), [3, 2, 1]);
    expect(far.asked.single.linkRequest.target, 't');

    far.onFollow = (asked) {
      final follow = asked.linkFollow.follow;
      far
        ..send(
          ServerMessage(
            linkFrame: LinkFrame(follow: follow, frame: [1]),
          ),
        )
        ..send(
          ServerMessage(
            linkFrame: LinkFrame(follow: follow + 1, frame: [9]),
          ),
        )
        ..send(
          ServerMessage(
            linkFrame: LinkFrame(follow: follow, frame: [2]),
          ),
        )
        ..send(
          ServerMessage(
            linkClosed: LinkClosed(follow: follow, code: 'unreachable'),
          ),
        );
    };
    final got = <Object>[];
    final done = Completer<void>();
    backend
        .linkFollow('t', [7])
        .listen(got.add, onError: got.add, onDone: done.complete);
    await done.future;
    expect(far.asked.last.linkFollow.target, 't');
    expect(far.asked.last.linkFollow.frame, [7]);
    expect(got, [
      [1],
      [2],
      isA<LinkFollowEnded>().having((e) => e.code, 'code', 'unreachable'),
    ]);
  });

  test('stopping a follow tells the Claktory', () async {
    final (backend, far) = await _connected();
    far.onFollow = (asked) => far.send(
      ServerMessage(
        linkFrame: LinkFrame(follow: asked.linkFollow.follow, frame: [5]),
      ),
    );
    final first = await backend.linkFollow('t', [7]).first;
    expect(first, [5]);
    await until(() => far.asked.any((asked) => asked.hasLinkUnfollow()));
    final follow = far.asked.firstWhere((asked) => asked.hasLinkFollow());
    expect(
      far.asked
          .lastWhere((asked) => asked.hasLinkUnfollow())
          .linkUnfollow
          .follow,
      follow.linkFollow.follow,
    );
  });
}
