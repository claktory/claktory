// The room client: every room request goes to the Claktory that hosts the
// person's rooms (Workspace.rooms.host) through their own Claktory, which
// carries it and can't read it. Each request is signed by this device with
// its tunnel key and its organization's pass, with a fresh seal key in its
// header; the host's answer, and each frame of a follow, comes back sealed
// to that key and is opened here, frames strictly in order.
import 'dart:async';
import 'dart:convert';

/// A JSON object as a room method takes or answers it.
typedef RoomJson = Map<String, Object?>;

/// Why a room request got no answer to use: the host's refusal code
/// (`no_room`, `too_many`, `not_granted`, `last_admin`, `bad_request`,
/// `bad_credentials`…), or [unreachable] when it never got there.
class RoomRefusal implements Exception {
  const RoomRefusal(this.code, [this.message = '']);

  final String code;
  final String message;

  static const unreachable = 'unreachable';

  /// Made an admin, refused: they can't make groups, so they can't run one.
  static const cantRun = 'cant_run';

  @override
  String toString() =>
      'RoomRefusal($code${message.isEmpty ? '' : ': $message'})';
}

/// What the screens need of the host: one method at a time, and a follow
/// of rooms whose frames come in order.
abstract class RoomLink {
  /// The host's answer to [method] with [body], opened; throws
  /// [RoomRefusal].
  Future<RoomJson> call(String method, RoomJson body);

  /// Follows [rooms] (`"*"` for every room the person can read, or a list
  /// of ids): frame 0 is the opening answer, `{"following":[…]}`, then
  /// one per message, members change, seen mark or room gone. The stream
  /// ends with a [RoomRefusal] when the follow stops (a gap or a repeat
  /// among the frames, the connection gone, the host's refusal).
  RoomFollow follow(Object rooms);
}

/// An open follow: its frames, and [close] to stop it.
class RoomFollow {
  RoomFollow(this.frames, this.close);

  final Stream<RoomJson> frames;
  final Future<void> Function() close;
}

/// A request signed for the host, ready to carry, and what opens its
/// answers: made fresh for each call and each follow.
abstract class SealedRequest {
  /// The signed request frame.
  List<int> get frame;

  /// The body of [frame], the host's next signed response frame (the
  /// opening answer first, then a follow's in the order they came), opened
  /// with this request's seal key at its place, which the request counts
  /// itself; throws [RoomRefusal] when it's a refusal, isn't the host's or
  /// doesn't open there.
  String open(List<int> frame);

  /// Drops the seal key: nothing more of its answers opens.
  void dispose();
}

/// Signs [method] with the JSON [body] for the host, as this device: the
/// app's Rust (app/rust/src/api/rooms.rs) over claktory-link's sealing.
typedef SignRoom = SealedRequest Function(String method, String body);

/// What carries frames for [CarriedRoomLink]: the person's own Claktory,
/// through LinkRequest and LinkFollow.
abstract class RoomCarrier {
  /// The host's response frame to [frame], exactly as it came; throws
  /// [RoomRefusal] when it can't be carried.
  Future<List<int>> request(String target, List<int> frame);

  /// Opens a follow with [frame]; the host's frames come exactly as they
  /// came, ending with an error when the carrier closes it.
  RoomCarried follow(String target, List<int> frame);
}

class RoomCarried {
  RoomCarried(this.frames, this.close);

  final Stream<List<int>> frames;
  final Future<void> Function() close;
}

/// [RoomLink] through the person's own Claktory.
class CarriedRoomLink implements RoomLink {
  CarriedRoomLink({
    required this.host,
    required this.sign,
    required this.carrier,
  });

  final String host;
  final SignRoom sign;
  final RoomCarrier carrier;

  @override
  Future<RoomJson> call(String method, RoomJson body) async {
    final request = sign(method, jsonEncode(body));
    try {
      final answer = await carrier.request(host, request.frame);
      return _object(request.open(answer));
    } finally {
      request.dispose();
    }
  }

  @override
  RoomFollow follow(Object rooms) {
    late final StreamController<RoomJson> out;
    RoomCarried? carried;
    SealedRequest? request;
    StreamSubscription<List<int>>? listening;
    var closed = false;
    Future<void> close() async {
      if (closed) return;
      closed = true;
      request?.dispose();
      request = null;
      await listening?.cancel();
      await carried?.close();
      if (!out.isClosed) await out.close();
    }

    void fail(Object error) {
      if (out.isClosed) return;
      out.addError(
        error is RoomRefusal
            ? error
            : const RoomRefusal(RoomRefusal.unreachable),
      );
      unawaited(close());
    }

    out = StreamController<RoomJson>(
      onListen: () {
        try {
          final signed = sign('room.follow', jsonEncode({'rooms': rooms}));
          request = signed;
          final open = carrier.follow(host, signed.frame);
          carried = open;
          // Frames are opened in the order they came, each at its place, so
          // one dropped, repeated or swapped fails to open and ends the
          // follow.
          listening = open.frames.listen(
            (frame) {
              if (closed) return;
              try {
                final body = _object(signed.open(frame));
                // The host's last frame when it ends the follow itself: a
                // close without it is a cut.
                if (body.length == 1 && body['end'] == true) {
                  unawaited(close());
                  return;
                }
                out.add(body);
              } catch (error) {
                fail(error);
              }
            },
            onError: fail,
            onDone: () => fail(const RoomRefusal(RoomRefusal.unreachable)),
          );
        } catch (error) {
          fail(error);
        }
      },
      onCancel: close,
    );
    return RoomFollow(out.stream, close);
  }
}

RoomJson _object(String body) {
  final decoded = jsonDecode(body);
  if (decoded is! Map<String, Object?>) {
    throw const RoomRefusal('bad_answer');
  }
  return decoded;
}
