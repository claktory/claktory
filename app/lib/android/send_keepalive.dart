import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../backend.dart';
import '../chats.dart' show chatTitle;

/// The channel to Android's keep-alive for sends (SendKeepAlive.kt): how
/// many of the person's sends are on their way, and to where.
const sendingChannel = MethodChannel('factory/sending');

/// One Claktory's sends on their way: messages and voice messages to
/// agents and chats, each by where it goes, and other work the person
/// waits on there (a recording's delivery, a pipe's message) by count
/// alone.
typedef ClaktorySends = ({List<String> places, int other});

/// What one Claktory has on its way now: what its outboxes hold that
/// hasn't failed, and its held work.
ClaktorySends sendsOf(Backend backend) {
  final workspace = backend.workspace.workspace;
  String agent(String id) =>
      workspace.agents.where((agent) => agent.id == id).firstOrNull?.name ?? '';
  String chat(String id) =>
      switch (workspace.chats.where((chat) => chat.id == id).firstOrNull) {
        final found? => chatTitle(found),
        null => '',
      };
  return (
    places: [
      for (final message in backend.outbox.inFlight) agent(message.agentId),
      for (final message in backend.chatOutbox.inFlight) chat(message.agentId),
    ],
    other: backend.holds.value ? 1 : 0,
  );
}

/// Every Claktory's sends together, as the native side takes them: how
/// many, and where they go when that's one place everyone can name ("" for
/// several, or one without a name).
({int count, String to}) pendingOf(Iterable<ClaktorySends> claktories) {
  var count = 0;
  final places = <String>{};
  var unplaced = false;
  for (final sends in claktories) {
    count += sends.places.length + sends.other;
    places.addAll(sends.places);
    if (sends.other > 0) unplaced = true;
  }
  final to = !unplaced && places.length == 1 ? places.single : '';
  return (count: count, to: to);
}

/// Tells Android's keep-alive whenever the sends on their way change, so a
/// send the person started finishes after they leave the app. Each
/// Claktory's connection reports its own; this sums them. The first send
/// is told as its Send is tapped: the outbox takes it before any await.
class AndroidSending {
  AndroidSending({bool? android})
    : _android = android ?? defaultTargetPlatform == TargetPlatform.android;

  /// The app's one, for every Claktory it connects to.
  static final instance = AndroidSending();

  final bool _android;
  final _by = <Object, ClaktorySends>{};

  /// What was told last, so the same isn't told again.
  ({int count, String to})? _told;

  /// [owner]'s sends are [sends] now.
  void report(Object owner, ClaktorySends sends) {
    _by[owner] = sends;
    _tell();
  }

  /// [owner] is gone: its sends with it.
  void forget(Object owner) {
    if (_by.remove(owner) == null) return;
    _tell();
  }

  void _tell() {
    if (!_android) return;
    final pending = pendingOf(_by.values);
    final told = _told;
    if (told != null && told.count == pending.count && told.to == pending.to) {
      return;
    }
    // Nothing was ever told and nothing's on its way: nothing to stop.
    if (told == null && pending.count == 0) return;
    _told = pending;
    sendingChannel
        .invokeMethod<bool>('pending', {
          'count': pending.count,
          'to': pending.to,
        })
        .then<void>(
          (_) {},
          onError: (Object error) {
            // An Android without it (an older build): sends finish on
            // return, as before.
            if (error is! MissingPluginException &&
                error is! PlatformException) {
              throw error;
            }
          },
        );
  }
}

/// Reports one Claktory's sends to [AndroidSending] as its outboxes and
/// held work change.
class SendReporter {
  SendReporter(this._backend, {AndroidSending? sending})
    : _sending = sending ?? AndroidSending.instance,
      _changes = Listenable.merge([
        _backend.outbox,
        _backend.chatOutbox,
        _backend.holds,
      ]) {
    _changes.addListener(_changed);
    _changed();
  }

  final Backend _backend;
  final AndroidSending _sending;
  final Listenable _changes;

  void _changed() => _sending.report(this, sendsOf(_backend));

  void dispose() {
    _changes.removeListener(_changed);
    _sending.forget(this);
  }
}
