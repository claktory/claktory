// The room client as the app runs it: requests signed and opened by the
// app's Rust (app/rust/src/api/rooms.rs), carried by the Claktory this
// device is connected to (LinkRequest, LinkFollow), as the organization
// identity that device joined with. A device paired only with the
// person's own Claktory has no pass to show, so no rooms.
import 'dart:async';

import '../backend.dart' show Backend, LinkFollowEnded, RequestFailure;
import '../tunnel/api/rooms.dart' as rust;
import 'room_client.dart';

/// [backend]'s rooms link: carried to the host its Workspace names, as
/// the organization identity it's connected with; null with no host, or
/// on a connection that isn't an organization identity's with its pass.
/// The same link while none of that changes.
RoomLink? carriedRoomLinkFor(Backend backend) {
  final host = backend.workspace.workspace.rooms.host;
  final target = backend.target;
  if (host.isEmpty || target == null || !target.ofOrg) return null;
  final asked = _Asked(
    host: host,
    org: target.org,
    deviceKey: backend.deviceKey(target),
    pass: backend.orgPass(target),
  );
  if (asked.org.isEmpty || asked.deviceKey.isEmpty || asked.pass.isEmpty) {
    return null;
  }
  final known = _links[backend];
  if (known != null && known.$1 == asked) return known.$2;
  final link = CarriedRoomLink(
    host: host,
    sign: asked.sign,
    carrier: BackendRoomCarrier(backend),
  );
  _links[backend] = (asked, link);
  return link;
}

final _links = Expando<(_Asked, RoomLink)>('carried room link');

/// Whether the person here holds only the message app, as this Claktory
/// says of them.
bool messageAppOnlyHere(Backend backend) =>
    backend.workspace.workspace.org.bundles.contains('message_app_only');

/// The organization's name, as this Claktory says it; null where it says
/// none.
String? orgNameHere(Backend backend) {
  final name = backend.workspace.workspace.org.orgName;
  return name.isEmpty ? null : name;
}

class _Asked {
  const _Asked({
    required this.host,
    required this.org,
    required this.deviceKey,
    required this.pass,
  });

  final String host;
  final String org;
  final String deviceKey;
  final String pass;

  SealedRequest sign(String method, String body) {
    try {
      return _RustRequest(
        rust.roomRequest(
          deviceKey: deviceKey,
          org: org,
          pass: pass,
          host: host,
          method: method,
          body: body,
        ),
      );
    } on rust.RoomError catch (error) {
      throw RoomRefusal(error.code, error.message);
    }
  }

  @override
  bool operator ==(Object other) =>
      other is _Asked &&
      other.host == host &&
      other.org == org &&
      other.deviceKey == deviceKey &&
      other.pass == pass;

  @override
  int get hashCode => Object.hash(host, org, deviceKey, pass);
}

class _RustRequest implements SealedRequest {
  _RustRequest(this._request) : frame = _request.frame();

  final rust.RoomRequest _request;

  @override
  final List<int> frame;

  @override
  String open(List<int> frame) {
    try {
      return _request.open(frame: frame);
    } on rust.RoomError catch (error) {
      throw RoomRefusal(error.code, error.message);
    }
  }

  @override
  void dispose() {
    if (!_request.isDisposed) _request.dispose();
  }
}

/// Carries room frames through the Claktory [backend] is connected to.
class BackendRoomCarrier implements RoomCarrier {
  BackendRoomCarrier(this.backend);

  final Backend backend;

  @override
  Future<List<int>> request(String target, List<int> frame) async {
    try {
      return await backend.linkRequest(target, frame);
    } on RequestFailure {
      throw const RoomRefusal(RoomRefusal.unreachable);
    }
  }

  @override
  RoomCarried follow(String target, List<int> frame) {
    StreamSubscription<List<int>>? listening;
    final frames = StreamController<List<int>>();
    frames.onListen = () {
      listening = backend
          .linkFollow(target, frame)
          .listen(
            frames.add,
            onError: (Object error) {
              final code =
                  error is LinkFollowEnded && error.code == 'bad_answer'
                  ? 'bad_answer'
                  : RoomRefusal.unreachable;
              frames.addError(RoomRefusal(code));
            },
            onDone: () => unawaited(frames.close()),
          );
    };
    Future<void> close() async {
      await listening?.cancel();
      if (!frames.isClosed) await frames.close();
    }

    frames.onCancel = close;
    return RoomCarried(frames.stream, close);
  }
}
