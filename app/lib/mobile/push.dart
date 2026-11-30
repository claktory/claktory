// Notifications pushed to this iPhone while the app isn't in front
// (notifications.md §3 in Research).
//
// Each Claktory this iPhone connects to gets its own registration: the push
// relay gives this iPhone a handle for its push token, this iPhone makes a
// 32-byte key, and both go to that Claktory (RegisterNotifications). The
// Claktory seals what it says with the key; Apple only ever carries the
// ciphertext, and the notification extension opens it here
// (app/ios/NotificationService, Runner/Push.swift).
//
// The handle and key are kept on the device, with its keychain (Runner/
// Notifications.swift), and sent again on every connect: the Claktory may
// have lost them (the device removed and paired again), and the same ones
// again change nothing there. The relay is asked for a new handle only when
// the token, the relay or the platform changed, or after 30 days.
//
// What notifies, and when, is the backend's: this only gets the iPhone
// registered. The person is asked whether Claktory may notify them in
// context: as a Claktory they've just paired lets the iPhone in, or the
// first time they send something from it ([PushRegistrar.askInContext]),
// never at launch.
import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart' show SchedulerBinding;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart' show AppLifecycleListener, BuildContext;

import '../backend.dart' show Backend;
import '../diagnostics_record.dart'
    show NotificationsKey, NotificationsKind, PushStep;
import '../notifications.dart' show claktoryId;
import '../protocol/factory/v1/factory.pb.dart';
import '../rail.dart' show Claktories, Claktory;
import 'device_permissions.dart'
    show NotificationsPermission, openAppSettingsPage;
import 'permission.dart'
    show
        PermissionFlow,
        PermissionStage,
        permissionHost,
        permissionHostCovered,
        permissionHosts,
        presentPermission;

/// Claktory's own push relay, when a Claktory's settings name none.
const defaultPushRelay = 'https://push.claktory.com';

/// The relay a dev build registers with (`--dart-define=FACTORY_PUSH_RELAY=`
/// a local or fake relay); never read by a release build.
const _devPushRelay = String.fromEnvironment('FACTORY_PUSH_RELAY');
const _dev = bool.fromEnvironment('FACTORY_DEV');

/// `--dart-define=PUSH_ASK=false`: the system never asks on its own
/// ([PushRegistrar.askInContext]), only from Settings: the claktory.com
/// film's phone camera, where no one can answer the system's alert.
const _askInContext = bool.fromEnvironment('PUSH_ASK', defaultValue: true);

/// A dev build may reach a relay on this computer over plain http (a local
/// claktory-push for tests); every other relay is https, since the token
/// goes to it.
bool loopbackDevRelay(Uri relay, {bool dev = _dev}) =>
    dev &&
    relay.scheme == 'http' &&
    (relay.host == '127.0.0.1' || relay.host == 'localhost');

/// The relay this device registers with for a Claktory whose settings name
/// [configured] (empty: Claktory's own); empty when it registers with none.
/// A dev build never uses Claktory's own: it allows so many registrations
/// an hour from one address, and the person's iPhone shares this Mac's, so
/// a Simulator's tests could keep it from registering. A dev build uses
/// FACTORY_PUSH_RELAY, else a relay the Claktory names other than Claktory's
/// own, else none.
String pushRelayFor(
  String configured, {
  bool dev = _dev,
  String devRelay = _devPushRelay,
}) {
  if (!dev) return configured.isEmpty ? defaultPushRelay : configured;
  if (devRelay.isNotEmpty) return devRelay;
  final named = Uri.tryParse(configured);
  final production = Uri.parse(defaultPushRelay);
  if (configured.isEmpty || named?.host == production.host) return '';
  return configured;
}

/// How long a handle from the relay is used before it's asked for afresh.
const pushRefresh = Duration(days: 30);

/// Whether the person lets Claktory notify them, and this iPhone's push
/// token (empty until Apple gives one).
@immutable
class PushState {
  const PushState({
    required this.permission,
    required this.token,
    required this.platform,
  });

  /// "not_determined", "denied" or "allowed"; "unavailable" on an Android
  /// phone that can't get pushes (a build without Firebase, a phone without
  /// Google Play services).
  final String permission;
  final String token;

  /// How pushes reach this device, as the relay and the Claktory name it:
  /// "apns", "apns_sandbox" (a build for development) or "fcm".
  final String platform;

  bool get allowed => permission == 'allowed';

  /// As the Claktory names it (SetActive.notifications,
  /// RegisterNotifications.permission; item 13).
  NotificationPermission get notificationPermission => switch (permission) {
    'allowed' => NotificationPermission.NOTIFICATION_PERMISSION_ALLOWED,
    'denied' => NotificationPermission.NOTIFICATION_PERMISSION_DENIED,
    'unavailable' => NotificationPermission.NOTIFICATION_PERMISSION_UNSUPPORTED,
    _ => NotificationPermission.NOTIFICATION_PERMISSION_NOT_ASKED,
  };

  /// As the Claktory names it (RegisterNotifications.platform).
  PushPlatform get pushPlatform => switch (platform) {
    'apns' => PushPlatform.PUSH_PLATFORM_APNS,
    'apns_sandbox' => PushPlatform.PUSH_PLATFORM_APNS_SANDBOX,
    'fcm' => PushPlatform.PUSH_PLATFORM_FCM,
    _ => PushPlatform.PUSH_PLATFORM_UNSPECIFIED,
  };

  static PushState fromMap(Object? map) {
    final values = map is Map ? map : const {};
    return PushState(
      permission: values['permission'] as String? ?? 'not_determined',
      token: values['token'] as String? ?? '',
      platform:
          values['platform'] as String? ??
          (values['sandbox'] == true ? 'apns_sandbox' : 'apns'),
    );
  }
}

/// What this iPhone registered for one Claktory.
@immutable
class PushRegistration {
  const PushRegistration({
    required this.handle,
    required this.token,
    required this.relay,
    required this.platform,
    required this.registered,
    required this.key,
  });

  final String handle;
  final String token;
  final String relay;
  final String platform;
  final DateTime registered;
  final Uint8List key;

  static PushRegistration? fromMap(Object? map) {
    if (map is! Map) return null;
    final key = map['key'];
    final handle = map['handle'];
    if (key is! Uint8List || handle is! String || handle.isEmpty) return null;
    final registered = map['registered'];
    return PushRegistration(
      handle: handle,
      token: map['token'] as String? ?? '',
      relay: map['relay'] as String? ?? '',
      platform: map['platform'] as String? ?? '',
      registered: DateTime.fromMillisecondsSinceEpoch(
        registered is int ? registered : 0,
      ),
      key: key,
    );
  }
}

/// This iPhone's side of pushes: its permission, token and what it keeps
/// for each Claktory (Notifications.swift's factory/push); a fake in tests.
abstract interface class PushDevice {
  Future<PushState> state();

  /// Asks the person, the first time; allowed, the token follows on
  /// [tokens].
  Future<String> ask();

  /// The Claktories it keeps a key for, by id.
  Future<List<String>> kept();

  /// This iPhone's push token, as Apple gives it.
  Stream<PushState> get tokens;

  Future<PushRegistration?> registration(String claktory);

  /// Keeps [handle] for [claktory], with its key (made when there's none),
  /// and answers the key.
  Future<Uint8List> register(
    String claktory, {
    required String handle,
    required String token,
    required String relay,
    required String platform,
  });

  Future<void> forget(String claktory);
}

/// The push relay: a handle for a push token, and none any more.
abstract interface class PushRelay {
  Future<String> register(String relay, String platform, String token);

  /// [handle] no longer pushes: the relay forgets it, and the Claktory that
  /// pushes to it hears it's gone.
  Future<void> unregister(String relay, String handle);
}

/// Registers this iPhone with each Claktory it's connected to, once the
/// person allows notifications.
class PushRegistrar {
  /// The app's, for what asks the person in context
  /// ([askInContext]); none until the app makes it (an iPhone's).
  static PushRegistrar? current;

  PushRegistrar({
    required this.claktories,
    required this.device,
    required this.relay,
    DateTime Function()? now,
  }) : _now = now ?? DateTime.now {
    // Each Claktory hears whether this device shows notifications with
    // every SetActive (item 13), and again whenever that changes.
    Backend.notificationPermission = _permission;
    _lifecycle = AppLifecycleListener(
      onResume: () {
        unawaited(refresh());
        unawaited(_askAgainIfLost());
      },
    );
    permissionHosts.addListener(_newHost);
    claktories.addListener(_follow);
    _tokens = device.tokens.listen((state) {
      _state = state;
      _syncAll();
    });
    _paired = {...claktories.all};
    _follow();
    unawaited(_start());
  }

  /// The Claktories this device had when the app started: any other was
  /// paired since, and its first connection asks ([askInContext]).
  late final Set<Claktory> _paired;

  final Claktories claktories;
  final PushDevice device;

  /// Where setting up notifications last failed, by the connection to each
  /// Claktory it failed for, until it works: Settings → Notifications says
  /// so, with Try again ([retry]).
  final failures = ValueNotifier<Map<Backend, PushStep>>(const {});

  /// Sets notifications up with [backend]'s Claktory again, now.
  void retry(Backend backend) {
    for (final claktory in claktories.all) {
      if (identical(claktory.backend, backend)) _sync(claktory);
    }
  }

  void _failed(Backend backend, PushStep? step) {
    final now = {...failures.value};
    if (step == null) {
      if (now.remove(backend) == null) return;
    } else {
      if (now[backend] == step) return;
      now[backend] = step;
    }
    failures.value = now;
  }

  final PushRelay relay;
  final DateTime Function() _now;

  late final StreamSubscription<PushState> _tokens;
  late final AppLifecycleListener _lifecycle;
  PushState? _current;

  PushState? get _state => _current;

  /// The permission as last read ([PushState.permission]); null until it
  /// is. The pairing screen says an Android phone that can't get pushes
  /// gets no notifications yet.
  final permissionNow = ValueNotifier<String?>(null);

  /// A permission that changed (allowed or turned off in the system's
  /// Settings, the person's answer) is said to every Claktory connected.
  set _state(PushState? next) {
    final before = _current?.permission;
    _current = next;
    if (next != null) permissionNow.value = next.permission;
    if (next == null || next.permission == before) return;
    for (final claktory in claktories.all) {
      claktory.backend.resendActive();
    }
  }

  /// What this device says of its notifications: unsaid until it's read.
  NotificationPermission _permission() =>
      _current?.notificationPermission ??
      NotificationPermission.NOTIFICATION_PERMISSION_UNSPECIFIED;
  final _followed = <Claktory, VoidCallback>{};
  final _syncing = <Claktory, Future<void>>{};
  bool _asked = false;

  Future<void> _start() async {
    _state = await _safely(device.state);
    await _prune();
    _syncAll();
  }

  /// Keys of Claktories removed while the app wasn't running go, once the
  /// device's list of them was read.
  Future<void> _prune() async {
    final kept = await _safely(device.kept) ?? const <String>[];
    if (claktories.connections.readFailure != null) return;
    final ids = {for (final claktory in claktories.all) claktoryId(claktory)};
    for (final id in kept) {
      if (!ids.contains(id)) await _forget(id);
    }
  }

  /// Follows each Claktory's connection: registered on every connect.
  void _follow() {
    final open = claktories.all.toSet();
    for (final gone in [
      for (final claktory in _followed.keys)
        if (!open.contains(claktory)) claktory,
    ]) {
      gone.backend.connectedSince.removeListener(_followed.remove(gone)!);
      _forgetIfRemoved(gone);
    }
    for (final claktory in open) {
      if (_followed.containsKey(claktory)) continue;
      void connected() {
        if (claktory.backend.connectedSince.value == null) return;
        _sync(claktory);
        // Just paired, and in: the person paired this iPhone to hear from
        // their agents, so the system asks now whether Claktory may notify
        // them, rather than only once they first send something.
        if (_paired.add(claktory)) unawaited(_askOnceIn(claktory));
      }

      _followed[claktory] = connected;
      claktory.backend.connectedSince.addListener(connected);
      connected();
    }
  }

  /// The in-context ask for [claktory], just paired: once its workspace is
  /// in and the window has drawn it, so a first-launch step it brings
  /// ("What's your name?") covers the window first and the ask waits for it.
  Future<void> _askOnceIn(Claktory claktory) async {
    final store = claktory.backend.workspace;
    if (!store.received) {
      final arrived = Completer<void>();
      void check() {
        if (store.received && !arrived.isCompleted) arrived.complete();
      }

      store.addListener(check);
      await arrived.future.timeout(_workspaceWait, onTimeout: () {});
      store.removeListener(check);
    }
    // The frame that builds what it brings, then the one after it, where
    // the screen says it's covered.
    await SchedulerBinding.instance.endOfFrame;
    await SchedulerBinding.instance.endOfFrame;
    await askInContext();
  }

  static const _workspaceWait = Duration(seconds: 10);

  /// [gone] is no longer among this device's Claktories: the person
  /// removed it. Its key goes, so a push from it no longer opens, nor can
  /// a tap reach it. (Only when the device's list was read: one that
  /// couldn't be read isn't a removal.)
  void _forgetIfRemoved(Claktory gone) {
    final connections = claktories.connections;
    if (connections.readFailure != null) return;
    final id = claktoryId(gone);
    if (id == 'local') return;
    if (claktories.all.any((each) => claktoryId(each) == id)) return;
    unawaited(_forget(id));
  }

  /// [id]'s handle is unregistered at the relay (as best it can: offline,
  /// the key still goes), so its Claktory stops pushing to this device, then
  /// its key goes.
  Future<void> _forget(String id) async {
    final kept = await _safely(() => device.registration(id));
    if (kept != null && kept.relay.isNotEmpty) {
      await _safely(() => relay.unregister(kept.relay, kept.handle));
    }
    await _safely(() => device.forget(id));
  }

  void _syncAll() {
    for (final claktory in claktories.all) {
      if (claktory.backend.connectedSince.value != null) _sync(claktory);
    }
  }

  /// One at a time for each Claktory: a connect while one runs waits for
  /// it, then goes again.
  void _sync(Claktory claktory) {
    final before = _syncing[claktory] ?? Future<void>.value();
    late final Future<void> next;
    next = before.then((_) => _register(claktory)).whenComplete(() {
      if (identical(_syncing[claktory], next)) _syncing.remove(claktory);
    });
    _syncing[claktory] = next;
  }

  Future<void> _register(Claktory claktory) async {
    final state = _state;
    if (state == null || !state.allowed || state.token.isEmpty) return;
    final backend = claktory.backend;
    if (backend.connectedSince.value == null) return;
    final id = claktoryId(claktory);
    // This device's own Claktory: an iPhone has none.
    if (id == 'local') return;
    final settings = backend.workspace.workspace.settings.notifications;
    final relayUrl = pushRelayFor(settings.relay);
    if (relayUrl.isEmpty) {
      debugPrint(
        'a dev build registers for notifications only with '
        'FACTORY_PUSH_RELAY, never Claktory\'s own relay',
      );
      return;
    }
    var step = PushStep.other;
    var fresh = false;
    try {
      var kept = await device.registration(id);
      if (kept == null ||
          kept.token != state.token ||
          kept.relay != relayUrl ||
          kept.platform != state.platform ||
          _now().difference(kept.registered) > pushRefresh) {
        fresh = true;
        step = PushStep.relay;
        final handle = await relay.register(
          relayUrl,
          state.platform,
          state.token,
        );
        step = PushStep.key;
        final key = await device.register(
          id,
          handle: handle,
          token: state.token,
          relay: relayUrl,
          platform: state.platform,
        );
        kept = PushRegistration(
          handle: handle,
          token: state.token,
          relay: relayUrl,
          platform: state.platform,
          registered: _now(),
          key: key,
        );
      }
      step = PushStep.claktory;
      await backend.registerNotifications(
        RegisterNotifications(
          handle: kept.handle,
          key: kept.key,
          platform: state.pushPlatform,
          permission: state.notificationPermission,
        ),
      );
      _failed(backend, null);
      backend.diagnostics?.add(NotificationsKind.registered, {
        NotificationsKey.fresh: fresh,
      });
    } catch (error) {
      // The relay out of reach or refusing, the keychain or the Claktory:
      // shown in Settings, and tried again on the next connect.
      // Only what kind of failure: what it says could hold the token or
      // the handle, which never go in a log.
      var status = 0;
      if (error case PlatformException(code: 'keychain', :final details)) {
        if (details case {'step': 'registration'}) {
          step = PushStep.registration;
        }
        if (details case {'status': final int code}) status = code.abs();
      }
      debugPrint(
        "couldn't register for notifications at ${step.name} "
        '(${error.runtimeType}${status == 0 ? '' : ' $status'})',
      );
      _failed(backend, step);
      backend.diagnostics?.add(NotificationsKind.failed, {
        NotificationsKey.step: step,
        NotificationsKey.fresh: fresh,
        if (status != 0) NotificationsKey.status: status,
      });
    }
  }

  /// Whether the person lets Claktory notify them, and this device's push
  /// token, as last read; null before it's read.
  PushState? get state => _state;

  /// The person asked for notifications in Settings: the system asks
  /// (unless it has already), and a yes registers with every Claktory at
  /// once. Answers the state as it is now, read afresh (after the person
  /// changed it in the system's Settings, say).
  Future<PushState?> ask() async {
    _asked = true;
    // Afresh: the person may have changed it in the system's Settings.
    final state = await _safely(device.state) ?? _state;
    if (state != null && state.permission == 'not_determined') {
      final answer = await _safely(device.ask);
      if (answer == 'allowed') {
        _state = await _safely(device.state) ?? state;
        _syncAll();
      }
    }
    return refresh();
  }

  /// Reads the state again (the app came back from the system's
  /// Settings): newly allowed, it registers with every Claktory.
  Future<PushState?> refresh() async {
    final before = _state;
    _state = await _safely(device.state) ?? before;
    if (_state?.allowed == true && before?.allowed != true) _syncAll();
    return _state;
  }

  /// The person just did something they'd want to hear back about (paired
  /// this iPhone with a Claktory, or sent a message from it): the first
  /// time, the system asks whether Claktory may notify them. Once asked,
  /// never again.
  Future<void> askInContext() async {
    if (_asked || !_askInContext) return;
    _asked = true;
    final state = _state ?? await _safely(device.state);
    if (state == null || state.permission != 'not_determined') return;
    // Not over a first-launch step ("What's your name?"): once it's done.
    if (permissionHostCovered) {
      _held = true;
      return;
    }
    // Why first, in the permission sheet, where the person is (area 5a,
    // P3); with no screen to show it on, the system asks straight.
    final host = permissionHost;
    if (host != null && host.mounted) {
      await _askOn(host);
      return;
    }
    final answer = await _safely(device.ask);
    if (answer == 'allowed') {
      _state = await _safely(device.state) ?? state;
      _syncAll();
    }
  }

  /// The in-context ask on screen, until it closes.
  PermissionFlow? _asking;

  /// The in-context ask waiting for a first-launch step to go.
  var _held = false;

  Future<void> _askOn(BuildContext host) async {
    final permission = NotificationsPermission(this);
    final access = await permission.access();
    if (PermissionFlow.stageFor(access) == null || !host.mounted) return;
    final flow = PermissionFlow(permission, from: access);
    _asking = flow;
    await presentPermission(host, flow);
    // Closed in a window still showing: the person set it aside, or it's
    // answered. Gone with its window, it's kept, to ask again.
    if (identical(_asking, flow) && host.mounted) _asking = null;
  }

  /// A new window: an ask lost with the old one shows there, once it's
  /// built.
  void _newHost() {
    if (_held && !permissionHostCovered) {
      _held = false;
      Timer.run(() async {
        final host = permissionHost;
        if (host != null && host.mounted && !permissionHostCovered) {
          await _askOn(host);
        } else {
          _held = true;
        }
      });
      return;
    }
    if (_asking == null) return;
    // After the window registering it is built.
    Timer.run(() => unawaited(_askAgainIfLost()));
  }

  /// The ask went before an answer, its window with it (a resize between
  /// an iPad's narrow and wide layouts): asked again in the window
  /// showing now, or the next time the app comes back with a Claktory
  /// connected.
  Future<void> _askAgainIfLost() async {
    final flow = _asking;
    if (flow == null || flow.shown || flow.stage == PermissionStage.done) {
      return;
    }
    final state = await _safely(device.state) ?? _state;
    if (state == null || state.permission != 'not_determined') {
      if (identical(_asking, flow)) _asking = null;
      return;
    }
    final connected = claktories.all.any(
      (claktory) => claktory.backend.connectedSince.value != null,
    );
    final host = permissionHost;
    if (!connected || host == null || !host.mounted) return;
    if (!identical(_asking, flow) || flow.shown) return;
    _asking = null;
    await _askOn(host);
  }

  static NotificationPermission _unsaid() =>
      NotificationPermission.NOTIFICATION_PERMISSION_UNSPECIFIED;

  static Future<T?> _safely<T>(Future<T> Function() call) async {
    try {
      return await call();
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
  }

  void dispose() {
    if (identical(current, this)) current = null;
    if (Backend.notificationPermission == _permission) {
      Backend.notificationPermission = _unsaid;
    }
    _lifecycle.dispose();
    permissionHosts.removeListener(_newHost);
    claktories.removeListener(_follow);
    for (final entry in _followed.entries) {
      entry.key.backend.connectedSince.removeListener(entry.value);
    }
    _followed.clear();
    unawaited(_tokens.cancel());
    permissionNow.dispose();
  }
}

/// Android's notification settings for Claktory (factory/push, Android
/// only); the app's page in Settings where there's no such call.
Future<void> openNotificationSettings() async {
  try {
    await const MethodChannel('factory/push')
        .invokeMethod<void>('openSettings');
  } on MissingPluginException {
    await openAppSettingsPage();
  } on PlatformException {
    await openAppSettingsPage();
  }
}

/// Whether Android said a first no left it still to ask (factory/push
/// "state" refusedOnce): This phone's Permissions row reads Off with
/// Turn on…. False elsewhere.
Future<bool> notificationsRefusedOnce() async {
  try {
    final state = await const MethodChannel('factory/push')
        .invokeMethod<Object?>('state');
    return state is Map && state['refusedOnce'] == true;
  } on MissingPluginException {
    return false;
  } on PlatformException {
    return false;
  }
}

/// The iPhone's side, through factory/push (Notifications.swift), and an
/// Android phone's (PushChannel.kt), which answers the same calls.
class IosPushDevice implements PushDevice {
  IosPushDevice({this.channel = const MethodChannel('factory/push')}) {
    channel.setMethodCallHandler((call) async {
      if (call.method == 'token') {
        _tokens.add(PushState.fromMap(_withAllowed(call.arguments)));
      }
    });
  }

  final MethodChannel channel;
  final _tokens = StreamController<PushState>.broadcast();

  /// A token comes only once notifications are allowed.
  static Object? _withAllowed(Object? arguments) => {
    if (arguments is Map) ...arguments,
    'permission': 'allowed',
  };

  @override
  Stream<PushState> get tokens => _tokens.stream;

  @override
  Future<PushState> state() async =>
      PushState.fromMap(await channel.invokeMethod<Object?>('state'));

  @override
  Future<String> ask() async =>
      await channel.invokeMethod<String>('ask') ?? 'denied';

  @override
  Future<List<String>> kept() async =>
      await channel.invokeListMethod<String>('kept') ?? const [];

  @override
  Future<PushRegistration?> registration(String claktory) async =>
      PushRegistration.fromMap(
        await channel.invokeMethod<Object?>('registration', {
          'claktory': claktory,
        }),
      );

  @override
  Future<Uint8List> register(
    String claktory, {
    required String handle,
    required String token,
    required String relay,
    required String platform,
  }) async {
    final key = await channel.invokeMethod<Uint8List>('register', {
      'claktory': claktory,
      'handle': handle,
      'token': token,
      'relay': relay,
      'platform': platform,
    });
    if (key == null || key.length != 32) {
      throw StateError('no notification key');
    }
    return key;
  }

  @override
  Future<void> forget(String claktory) =>
      channel.invokeMethod<void>('forget', {'claktory': claktory});
}

/// Claktory's push relay over HTTPS: `POST {relay}/v1/register`.
class HttpPushRelay implements PushRelay {
  HttpPushRelay({HttpClient? client}) : _client = client ?? HttpClient();

  final HttpClient _client;

  @override
  Future<String> register(String relay, String platform, String token) async {
    final (status, json) = await _post(relay, 'v1/register', {
      'platform': platform,
      'token': token,
    });
    final handle = json is Map ? json['handle'] : null;
    if (status != 200 || handle is! String || handle.isEmpty) {
      throw HttpException('the push relay answered $status');
    }
    return handle;
  }

  @override
  Future<void> unregister(String relay, String handle) async {
    final (status, _) = await _post(relay, 'v1/unregister', {'handle': handle});
    if (status != 200) {
      throw HttpException('the push relay answered $status');
    }
  }

  Future<(int, Object?)> _post(
    String relay,
    String path,
    Map<String, String> body,
  ) async {
    final base = Uri.parse(relay);
    if (base.scheme != 'https' && !loopbackDevRelay(base)) {
      throw ArgumentError('a push relay is an https address: $relay');
    }
    final url = base.resolve(
      '${base.path.endsWith('/') ? '' : '${base.path}/'}$path',
    );
    final request = await _client
        .postUrl(url)
        .timeout(const Duration(seconds: 15));
    request.headers.contentType = ContentType.json;
    request.write(jsonEncode(body));
    final response = await request.close().timeout(const Duration(seconds: 15));
    final text = await response.transform(utf8.decoder).join();
    Object? json;
    try {
      json = text.isEmpty ? null : jsonDecode(text);
    } on FormatException {
      json = null;
    }
    return (response.statusCode, json);
  }
}
