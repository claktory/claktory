import 'dart:async';
import 'dart:io';

import 'package:factory_app/backend.dart';
import 'package:factory_app/connections.dart';
import 'package:factory_app/org/identity.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/rooms/room_client.dart';
import 'package:factory_app/rooms/room_wiring.dart';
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

void main() {
  test('stopping a follow tells the Claktory, and the carrier passes its '
      'frames through', () async {
    final (backend, far) = await _connected();
    far.onFollow = (asked) => far.send(
      ServerMessage(
        linkFrame: LinkFrame(follow: asked.linkFollow.follow, frame: [5]),
      ),
    );
    final carried = BackendRoomCarrier(backend).follow('t', [7]);
    final first = await carried.frames.first;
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

  test("on an organization identity's connection with its pass, the rooms "
      'host the Workspace names gets one link, a new one when the pass '
      'changes', () async {
    final backend = Backend(
      workspace: WorkspaceStore(),
      transcript: TranscriptStore(),
      explorer: ExplorerStore(),
      extensionView: ExtensionViewStore(),
      tunnels: FakeTunnels(FakeTunnel(0)),
    );
    addTearDown(backend.close);
    var pass = 'pass-1';
    backend
      ..deviceKey = ((_) => 'device-key')
      ..orgPass = ((_) => pass)
      ..connectTo(
        RemoteFactory.orgPlace(
          OrgIdentity(
            answer: LinkAnswer(
              link: Uri.parse('https://acme.claktory.com'),
              org: 'org-key',
            ),
            deviceKey: 'device-key',
            pass: pass,
          ),
          const OrgPlace(endpoint: 'cafe', name: 'Acme', role: OrgRole.org),
        ),
      );
    expect(carriedRoomLinkFor(backend), isNull, reason: 'no host yet');
    backend.workspace.apply(Workspace(rooms: Rooms(host: 'ab' * 32)));
    final link = carriedRoomLinkFor(backend);
    expect(link, isA<CarriedRoomLink>());
    expect((link! as CarriedRoomLink).host, 'ab' * 32);
    expect(carriedRoomLinkFor(backend), same(link));
    pass = 'pass-2';
    expect(carriedRoomLinkFor(backend), isNot(same(link)));
    pass = '';
    expect(carriedRoomLinkFor(backend), isNull, reason: 'waiting for a pass');
  });

  test('no rooms link without a rooms host, or on a connection that is not '
      "an organization identity's", () async {
    final (backend, _) = await _connected();
    expect(carriedRoomLinkFor(backend), isNull);
    backend.workspace.apply(Workspace(rooms: Rooms(host: 'ab' * 32)));
    expect(backend.target, isNull);
    expect(carriedRoomLinkFor(backend), isNull);
  });

  test('message app only and the organization name come from what this '
      'Claktory says of the person', () async {
    final (backend, _) = await _connected();
    expect(messageAppOnlyHere(backend), isFalse);
    expect(orgNameHere(backend), isNull);
    backend.workspace.apply(
      Workspace(
        org: OrgHere(orgName: 'Acme', bundles: ['message_app_only']),
      ),
    );
    expect(messageAppOnlyHere(backend), isTrue);
    expect(orgNameHere(backend), 'Acme');
  });
}
