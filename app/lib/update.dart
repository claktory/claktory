import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/widgets.dart';

import 'android/android_app_updates.dart';
import 'app_update.dart';
import 'backend.dart';
import 'changelog.dart';
import 'claktory_identity.dart' show claktoryName;
import 'compatibility.dart' show Mismatch, mismatch;
import 'controls.dart';
import 'devices.dart' show thisDeviceKind;
import 'identity.dart';
import 'mobile/lines.dart' show ActionLine;
import 'mobile/metrics.dart' show TypeScale;
import 'mobile/platform_policy.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'tell_rivet.dart';
import 'tunnel_client.dart' show TunnelPath;
import 'usage_wait.dart';

/// What this app knows about its own build, for offering and installing
/// updates.
class AppBuild {
  const AppBuild({
    required this.version,
    required this.bundlePath,
    required this.quit,
    this.updater = const AppUpdater(),
  });

  /// The running app: its stamped version, the bundle it runs from, and
  /// quitting by exiting the process.
  factory AppBuild.current() {
    final windowsRoot = Platform.isWindows
        ? windowsInstallRoot(
            Platform.resolvedExecutable,
            (path) => File(path).existsSync(),
          )
        : '';
    return AppBuild(
      version: const String.fromEnvironment(
        'FACTORY_VERSION',
        defaultValue: 'dev',
      ),
      bundlePath: Platform.isWindows
          ? windowsRoot
          : bundlePathOf(Platform.resolvedExecutable),
      quit: windowsRoot.isEmpty
          ? () => exit(0)
          : () => unawaited(restartThroughLauncher(windowsRoot)),
    );
  }

  /// Stamped by the build scripts, e.g. "2026.11.18-1652"; "dev" when not.
  final String version;

  /// The app bundle this runs from (…/Factory.app); empty when it isn't in
  /// one.
  final String bundlePath;

  /// Quits the app so its bundle can be replaced; on Windows, where the
  /// update lays the new version down beside it, it starts again in it.
  final VoidCallback quit;

  /// Replaces this app with a Factory's on another machine.
  final AppUpdater updater;
}

/// The macOS bundle an executable is in: …/X.app/Contents/MacOS/X gives
/// …/X.app. Empty for an executable outside a bundle.
String bundlePathOf(String executable) {
  const inside = '.app/Contents/MacOS/';
  final index = executable.lastIndexOf(inside);
  return index < 0 ? '' : executable.substring(0, index + '.app'.length);
}

/// Where Claktory is installed on Windows, for an executable in
/// `<root>\app\<version>\` with the launcher at `<root>\Claktory.exe`
/// ([exists]): `<root>`. An update lays the next version down beside it
/// there. Empty for any other executable (a build run from where it was
/// built), whose updates are the backend's alone.
String windowsInstallRoot(String executable, bool Function(String) exists) {
  final parts = executable.split('\\');
  if (parts.length < 4) return '';
  final version = parts[parts.length - 2];
  if (parts[parts.length - 3].toLowerCase() != 'app' ||
      !RegExp(r'^\d+(\.\d+)*$').hasMatch(version)) {
    return '';
  }
  final root = parts.sublist(0, parts.length - 3).join('\\');
  if (root.isEmpty || !exists('$root\\Claktory.exe')) return '';
  return root;
}

/// Starts Claktory again through its launcher at [root], which waits for
/// this app to have quit, then quits it.
Future<void> restartThroughLauncher(String root) async {
  try {
    await Process.start('$root\\Claktory.exe', [
      '--after',
      '$pid',
    ], mode: ProcessStartMode.detached);
  } finally {
    exit(0);
  }
}

/// Whether [release] is newer than [version], by [compareVersions]. An
/// unstamped build ("dev") is never offered an update.
bool isNewer(String release, String version) =>
    release.isNotEmpty && compareVersions(release, version) > 0;

/// Orders versions by when they were made, as the backend does
/// (`update::compare_versions`): the old date stamps first, as text among
/// themselves; then numbered versions part by part (v0.1.10 after v0.1.9),
/// a build with "-…" after its numbers ("v0.1.3-dev.x") just before the
/// release it leads to, and builds by what follows the "-"; "dev" last.
int compareVersions(String a, String b) {
  final (rankA, rankB) = (_versionRank(a), _versionRank(b));
  if (rankA.$1 != rankB.$1) return rankA.$1.compareTo(rankB.$1);
  switch ((rankA.$2, rankB.$2)) {
    case (null, null):
      // Both date stamps, or both "dev".
      return a.compareTo(b);
    case ((final numbersA, final buildA)?, (final numbersB, final buildB)?):
      for (var i = 0; i < 3; i++) {
        final order = numbersA[i].compareTo(numbersB[i]);
        if (order != 0) return order;
      }
      if (buildA == null || buildB == null) {
        return buildA == buildB ? 0 : (buildA == null ? 1 : -1);
      }
      return buildA.compareTo(buildB);
    default:
      return 0;
  }
}

/// A version's kind (0 a date stamp, 1 numbered, 2 "dev") and, numbered,
/// its three numbers and the build after "-", if any.
(int, (List<BigInt>, String?)?) _versionRank(String version) {
  if (version == 'dev') return (2, null);
  final numbered = RegExp(
    r'^v(\d+)\.(\d+)\.(\d+)(?:-(.*))?$',
    dotAll: true,
  ).firstMatch(version);
  if (numbered == null) return (0, null);
  return (
    1,
    (
      [for (var i = 1; i <= 3; i++) BigInt.parse(numbered.group(i)!)],
      numbered.group(4),
    ),
  );
}

/// Whether to offer [Workspace.latestRelease]: the backend is older than
/// it, or this app is where Update replaces it ([replacesItself]). Never in
/// the Android app ([updatesHere]). An iPhone's or iPad's app behind it,
/// with nothing for the Claktory to install, isn't an update to offer: its
/// app comes from its store ([appBehind]).
bool updateOffered(Workspace workspace, String appVersion) =>
    updatesHere &&
    (restartsBackend(workspace) ||
        (replacesItself && isNewer(workspace.latestRelease, appVersion)));

/// The release this device's app is behind, where Update can't replace
/// the app (an iPhone, an iPad: [replacesItself] false) and the Claktory
/// has nothing to install: there's nothing to update here, only to say so
/// ([AppBehindNote]). Null otherwise, and in the Android app, which has its
/// own notice ([AndroidUpdateNotice]).
String? appBehind(Workspace workspace, String appVersion) =>
    updatesHere &&
        !replacesItself &&
        !restartsBackend(workspace) &&
        isNewer(workspace.latestRelease, appVersion)
    ? workspace.latestRelease
    : null;

/// What [AppBehindNote] says.
String appBehindText(String release) =>
    'A newer Claktory app ($release) is in the App Store or TestFlight. '
    'Your Claktory is already up to date.';

/// Whether this app replaces itself when it updates: a desktop's does (as
/// the banner's Update), a phone's or tablet's comes from its store, so
/// there Update updates only the Claktory.
bool get replacesItself => switch (defaultTargetPlatform) {
  TargetPlatform.macOS ||
  TargetPlatform.linux ||
  TargetPlatform.windows => true,
  _ => false,
};

/// The backend the update on offer brings: [Workspace.latestBackend], or
/// [Workspace.latestRelease] when it doesn't say.
String offeredBackend(Workspace workspace) => workspace.latestBackend.isEmpty
    ? workspace.latestRelease
    : workspace.latestBackend;

/// The paired devices, other than [thisDevice], whose app won't connect
/// after the update on offer until it's updated: the backend's
/// word (PairedDevice.update_leaves_behind), by its kept app versions.
List<PairedDevice> leftBehind(Workspace workspace, String thisDevice) => [
  for (final device in workspace.remote.devices)
    if (device.updateLeavesBehind && device.id != thisDevice) device,
];

/// What the update's offer says of [devices] ([leftBehind]); null when
/// there are none.
String? leftBehindText(List<PairedDevice> devices) =>
    switch ([for (final device in devices) device.name]) {
      [] => null,
      [final one] =>
        "$one won't connect after this update until its app is updated.",
      [...final rest, final last] =>
        "${rest.join(', ')} and $last won't connect after this update until "
            'their apps are updated.',
    };

/// Whether this device's own app can't follow the update on offer, where
/// the update doesn't replace it ([replacesApp] false: a phone's or
/// tablet's comes from its store): its own row says so
/// (PairedDevice.update_leaves_behind), or, with a backend too old to
/// say, its build is on another line than the backend on offer. Updating
/// would lock it out, so it isn't offered there.
bool cantFollowUpdate(
  Workspace workspace, {
  required String thisDevice,
  required String appVersion,
  required bool replacesApp,
}) {
  if (replacesApp || !restartsBackend(workspace)) return false;
  return workspace.remote.devices.any(
        (device) => device.id == thisDevice && device.updateLeavesBehind,
      ) ||
      mismatch(appVersion, offeredBackend(workspace)) == Mismatch.appOlder;
}

/// What a device that can't follow the update says in its place
/// ([cantFollowUpdate]): its app first, then the Claktory. The iPhone and
/// iPad app comes from the App Store or TestFlight; the Android app from
/// its download page, which Download beside it opens.
String updateAppFirstText(String claktory, String release) => updatesHere
    ? "Update this $thisDeviceKind's app first, from the App Store or "
          'TestFlight. Then $claktory can update to Claktory $release.'
    : "Update this $thisDeviceKind's app first: tap Download for its new "
          'version. Then $claktory can update to Claktory $release.';

/// Whether this app offers Claktory's updates and installs them: not the
/// Android app, whose new version is a new APK from its link, so it never
/// shows the update banner or touches the installer. The Android app is
/// Android with Android's own policy, a touch one (tests run as Android
/// with the desktop policy unless they turn Android's on).
bool get updatesHere =>
    defaultTargetPlatform != TargetPlatform.android ||
    !PhonePlatformPolicy.current.touch;

/// Whether installing the latest release replaces the backend, which
/// restarts it; a release that only changed the app leaves it running.
bool restartsBackend(Workspace workspace) => isNewer(
  workspace.latestBackend.isEmpty
      ? workspace.latestRelease
      : workspace.latestBackend,
  workspace.version,
);

/// What Update does, in the banner and in Settings: installs
/// [Workspace.latestRelease]. An app older than it is replaced too ([app]):
/// on a Claktory on another machine the app fetches the release's own,
/// with [onProgress] saying how far (null once it's done). Says whether
/// this app is being replaced, so it should quit now; throws what went
/// wrong.
///
/// There the Claktory updates first, since it has the release already,
/// and the app's download follows, over its restart and any drop of the
/// connection: a slow link never holds the Claktory back. Only a
/// release this app can't work with (another line, [mismatch]) is
/// downloaded first, so the app never faces a Claktory it can't follow.
Future<bool> installLatest(
  AppScope scope,
  Workspace workspace, {
  void Function(UpdateProgress?)? onProgress,
  bool app = true,
}) async {
  if (_underWay case final running?) {
    // Already under way: this joins it, rather than a second download of
    // the same app into the same folder.
    void forward() => onProgress?.call(running.progress.value);
    forward();
    running.progress.addListener(forward);
    try {
      return await running.done;
    } finally {
      running.progress.removeListener(forward);
    }
  }
  final progress = ValueNotifier<UpdateProgress?>(null);
  void forward() => onProgress?.call(progress.value);
  progress.addListener(forward);
  final done = _install(
    scope,
    workspace,
    app: app,
    onProgress: (step) => progress.value = step,
  );
  final mine = (done: done, progress: progress);
  _underWay = mine;
  try {
    return await done;
  } finally {
    progress.removeListener(forward);
    if (identical(_underWay, mine)) _underWay = null;
  }
}

/// The update under way in this app, and how far it is. A banner or
/// Settings row made again meanwhile (the window rebuilt while the
/// Claktory restarts, say) joins it ([installLatest]).
({Future<bool> done, ValueNotifier<UpdateProgress?> progress})? _underWay;

/// Whether an update is under way in this app ([installLatest]).
bool get updateUnderWay => _underWay != null;

Future<bool> _install(
  AppScope scope,
  Workspace workspace, {
  required void Function(UpdateProgress?) onProgress,
  required bool app,
}) async {
  final build = scope.appBuild;
  final latest = workspace.latestRelease;
  // Only an app older than the release is replaced; the backend updates
  // itself whenever it's older. Without [app] (a phone, whose app isn't
  // Claktory's to replace), only the backend.
  final appOlder = app && isNewer(latest, build.version);
  final remote = scope.backend.target != null;
  // A Factory on another machine can't reach this app's bundle, so the
  // app fetches the release's own, checks it and swaps itself.
  final fetches = remote && appOlder;
  final appFirst =
      fetches && mismatch(build.version, offeredBackend(workspace)) != null;
  Future<StagedApp> fetch() async {
    // Through the tunnel by a relay, not directly: the download goes gently
    // until the path is direct.
    final tunnel = scope.backend.tunnel;
    bool byRelay() => tunnel.value?.path == TunnelPath.relayed;
    final relayed = ValueNotifier(byRelay());
    void follow() => relayed.value = byRelay();
    tunnel.addListener(follow);
    try {
      final staged = await build.updater.stage(
        fetch: scope.backend.fetchApp,
        version: latest,
        bundlePath: build.bundlePath,
        connected: scope.backend.connected,
        relayed: relayed,
        onProgress: onProgress,
      );
      onProgress(null);
      return staged;
    } finally {
      tunnel.removeListener(follow);
      relayed.dispose();
    }
  }

  StagedApp? staged;
  try {
    if (appFirst) staged = await fetch();
    await scope.backend.installUpdate(
      !remote && appOlder ? build.bundlePath : '',
    );
    if (fetches && !appFirst) staged = await fetch();
    if (staged != null) {
      await build.updater.replace(staged, app: build.bundlePath);
    }
  } on Exception {
    if (staged != null) build.updater.discard(staged);
    rethrow;
  }
  return appOlder;
}

/// Why an update failed, whole: what Rivet is told.
String updateFailureText(Exception failure) => switch (failure) {
  RequestFailure(:final message) => message,
  UpdateFailure(:final message) => message,
  _ => '$failure',
};

/// Why an update failed, as the person reads it: the Claktory's own words,
/// which are written for them; else, since this app's own steps fail in a
/// system's words ("os error 2"), only what to do.
String updateFailureLine(Exception failure) => switch (failure) {
  RequestFailure(:final message) => "Couldn't update: $message",
  _ => "Couldn't update. Try again, or ask Rivet to fix it.",
};

/// The update on offer's title, wherever it shows: the sidebar's box, the
/// strip, a phone's drawer.
String updateReadyText(String release) => 'Claktory $release is ready';

/// What becomes of the agents at work when the update installs, said under
/// [updateReadyText]; null when there's nothing to say (none at work, and
/// the Claktory restarts).
String? updateCarriesOnText({required int working, required bool restarts}) =>
    !restarts
    ? 'Only the app restarts; agents keep working.'
    : switch (working) {
        0 => null,
        1 => '1 agent is working and will carry on after the update.',
        _ => "$working agents are working. They'll carry on after the update.",
      };

/// What Update is doing for one Claktory, shared by every place that
/// offers it (the strip, the sidebar's box, Settings' Version row), so
/// Update in one shows as under way in all of them.
class UpdateRun extends ChangeNotifier {
  UpdateRun._(this._connected) {
    _connected.addListener(_reconnected);
  }

  static final _runs = Expando<UpdateRun>();

  /// [backend]'s.
  static UpdateRun of(Backend backend) =>
      _runs[backend] ??= UpdateRun._(backend.connected);

  final ValueNotifier<bool> _connected;

  bool _updating = false;

  /// Update was pressed and isn't done: installing, or waiting for the
  /// Claktory to come back from its restart.
  bool get updating => _updating;

  String? _failure;
  String? _failureDetail;

  /// Why the last Update didn't work, for the person ([updateFailureLine]);
  /// null when it did, or hasn't been pressed.
  String? get failure => _failure;

  /// [failure] whole, for Rivet.
  String? get failureDetail => _failureDetail;

  UpdateProgress? _progress;

  /// How far fetching the app from a Claktory on another machine is.
  UpdateProgress? get progress => _progress;

  /// The install itself is under way (a download carries on over the
  /// Claktory's restart).
  var _installing = false;

  /// Lets Update be pressed again if a Claktory that should restart doesn't.
  Timer? _restartTimeout;

  /// How many places show it: once none does, nothing waits on a timer.
  var _shown = 0;

  void _set(void Function() change) {
    change();
    notifyListeners();
  }

  /// A place that offers Update came into the window: while an update
  /// started by another is under way in this app ([updateUnderWay]), it
  /// shows that one.
  void shown(AppScope scope, Workspace workspace) {
    _shown++;
    if (updateUnderWay && !_updating) unawaited(update(scope, workspace));
  }

  void hidden() {
    if (--_shown > 0) return;
    _restartTimeout?.cancel();
    _restartTimeout = null;
    if (!_installing) _updating = false;
  }

  /// The restarted Claktory is back: if it still needs updating, Update is
  /// offered again.
  void _reconnected() {
    if (_connected.value && _updating && !_installing) {
      _set(() => _updating = false);
    }
  }

  /// Installs the latest release ([installLatest]), quitting this app when
  /// it's being replaced.
  Future<void> update(AppScope scope, Workspace workspace) async {
    final restarts = restartsBackend(workspace);
    _set(() {
      _updating = true;
      _failure = null;
      _failureDetail = null;
      _progress = null;
    });
    final bool appReplaced;
    _installing = true;
    try {
      appReplaced = await installLatest(
        scope,
        workspace,
        // An iPhone's or iPad's app comes from its store: Update updates
        // only the Claktory there.
        app: replacesItself,
        onProgress: (progress) => _set(() => _progress = progress),
      );
    } on Exception catch (failure) {
      _set(() {
        _updating = false;
        _progress = null;
        _failure = updateFailureLine(failure);
        _failureDetail = updateFailureText(failure);
      });
      return;
    } finally {
      _installing = false;
    }
    if (appReplaced) {
      // This app's bundle is replaced once it's gone, then reopened: by the
      // backend on this Mac, or by the swap it just started.
      scope.appBuild.quit();
    } else if (!restarts) {
      _set(() => _updating = false);
    } else if (_shown > 0) {
      // The Claktory restarts: the connection drops and comes back, and the
      // offer goes once the versions match.
      _restartTimeout?.cancel();
      _restartTimeout = Timer(const Duration(seconds: 15), () {
        _restartTimeout = null;
        if (_connected.value) _set(() => _updating = false);
      });
    }
  }
}

/// How long the app is away before coming back to the front asks for a
/// check ([UpdateCheckOnReturn]): the Claktory's own checks' interval.
const updateCheckAway = Duration(minutes: 15);

/// Asks the Claktory shown to check for updates when the app comes back to
/// the front after [updateCheckAway] or more away (a Mac's window active
/// again, a phone's or tablet's app in the foreground), so a release
/// published meanwhile shows at once. The Claktory checks only when its
/// last check is that old too.
class UpdateCheckOnReturn extends StatefulWidget {
  const UpdateCheckOnReturn({super.key, required this.child, this.now});

  final Widget child;

  /// The time, in tests.
  final DateTime Function()? now;

  @override
  State<UpdateCheckOnReturn> createState() => _UpdateCheckOnReturnState();
}

class _UpdateCheckOnReturnState extends State<UpdateCheckOnReturn> {
  late final AppLifecycleListener _lifecycle;

  /// When the app last left the front; null while it's there.
  DateTime? _left;

  /// The Claktory to ask once it's connected again, when the app came back
  /// after [updateCheckAway] while its link was still reconnecting, and when
  /// the app had left ([_left] again if it leaves before then).
  ({Backend backend, DateTime left})? _waiting;

  DateTime _now() => widget.now?.call() ?? DateTime.now();

  @override
  void initState() {
    super.initState();
    _lifecycle = AppLifecycleListener(
      onResume: _back,
      onInactive: _leave,
      onHide: _leave,
    );
  }

  void _leave() {
    final waiting = _stopWaiting();
    _left ??= waiting?.left ?? _now();
  }

  void _back() {
    final left = _left;
    _left = null;
    if (left == null || !mounted) return;
    if (_now().difference(left) < updateCheckAway) return;
    final backend = AppScope.scope(context).backend;
    if (backend.connected.value) return _check(backend);
    _stopWaiting();
    _waiting = (backend: backend, left: left);
    backend.connected.addListener(_connected);
  }

  void _connected() {
    final waiting = _waiting;
    if (waiting == null || !waiting.backend.connected.value) return;
    _stopWaiting();
    _check(waiting.backend);
  }

  void _check(Backend backend) => unawaited(
    backend.checkForUpdates(ifStale: true).catchError((Object _) {}),
  );

  ({Backend backend, DateTime left})? _stopWaiting() {
    final waiting = _waiting;
    _waiting = null;
    waiting?.backend.connected.removeListener(_connected);
    return waiting;
  }

  @override
  void dispose() {
    _stopWaiting();
    _lifecycle.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.child;
}

/// The update on offer as every place shows it ([UpdateOffer]).
class UpdateOfferView {
  const UpdateOfferView({
    required this.release,
    required this.working,
    required this.restarts,
    required this.undone,
    required this.updating,
    required this.failure,
    required this.onUpdate,
    this.failureDetail,
    this.progress,
    this.machine = '',
    this.news = false,
    this.behind,
    this.appFirst,
  });

  final String release;

  /// How many agents are at work.
  final int working;

  /// Updating restarts the Claktory (not just the app).
  final bool restarts;

  /// Why the last update was undone; empty when it wasn't.
  final String undone;
  final bool updating;

  /// Why the last Update didn't work, as the person reads it.
  final String? failure;

  /// [failure] whole, for Rivet.
  final String? failureDetail;

  /// Update; null while it's under way.
  final VoidCallback? onUpdate;

  /// How far fetching the app from the other machine is, while it is.
  final UpdateProgress? progress;

  /// That machine's name.
  final String machine;

  /// The changelog says what the update brings, so What's new can show it.
  final bool news;

  /// The paired devices the update would leave behind ([leftBehindText]);
  /// null when none.
  final String? behind;

  /// This device can't follow the update (its app is from its store): what
  /// to do first, said in place of the offer, with no Update.
  final String? appFirst;

  /// The offer's title: [updateReadyText], or what to do first.
  String get title => appFirst ?? updateReadyText(release);

  /// What becomes of the working agents ([updateCarriesOnText]).
  String? get carriesOn => appFirst != null
      ? null
      : updateCarriesOnText(working: working, restarts: restarts);

  /// Update's words as it stands.
  String get action => updating
      ? 'Updating…'
      : undone.isNotEmpty || failure != null
      ? 'Try again'
      : 'Update';

  /// Something went wrong: the last Update, or the update itself undone.
  String? get error =>
      failureDetail ?? failure ?? (undone.isEmpty ? null : undone);
}

/// The update on offer, built by [builder] where it shows, while one is
/// offered here ([updateOffered]); nothing otherwise. Each place reads the
/// same [UpdateRun].
class UpdateOffer extends StatefulWidget {
  const UpdateOffer({super.key, required this.builder});

  final Widget Function(BuildContext context, UpdateOfferView offer) builder;

  @override
  State<UpdateOffer> createState() => _UpdateOfferState();
}

class _UpdateOfferState extends State<UpdateOffer> {
  UpdateRun? _run;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final scope = AppScope.scope(context);
    final run = UpdateRun.of(scope.backend);
    if (run == _run) return;
    _run?.hidden();
    _run = run;
    run.shown(scope, scope.backend.workspace.workspace);
  }

  @override
  void dispose() {
    _run?.hidden();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.scope(context);
    final store = scope.backend.workspace;
    final run = _run!;
    return ListenableBuilder(
      listenable: Listenable.merge([store, run]),
      builder: (context, _) {
        final workspace = store.workspace;
        final latest = workspace.latestRelease;
        if (!updateOffered(workspace, scope.appBuild.version)) {
          return const SizedBox.shrink();
        }
        var working = 0;
        for (final agent in workspace.agents) {
          // One waiting out its usage limits isn't busy: it waits again
          // after the restart, as it would have.
          if (atWork(agent)) working++;
        }
        final thisDevice = scope.backend.deviceId;
        return widget.builder(
          context,
          UpdateOfferView(
            release: latest,
            behind: leftBehindText(leftBehind(workspace, thisDevice)),
            appFirst:
                cantFollowUpdate(
                  workspace,
                  thisDevice: thisDevice,
                  appVersion: scope.appBuild.version,
                  replacesApp: replacesItself,
                )
                ? updateAppFirstText(claktoryName(scope.backend), latest)
                : null,
            working: working,
            restarts: restartsBackend(workspace),
            undone: workspace.updateError,
            updating: run.updating,
            failure: run.failure,
            failureDetail: run.failureDetail,
            progress: run.progress,
            machine: workspace.remote.machine.isNotEmpty
                ? workspace.remote.machine
                : scope.backend.target?.label ?? '',
            onUpdate: run.updating
                ? null
                : () => unawaited(run.update(scope, workspace)),
            news: newVersions(
              workspace,
              scope.appBuild.version,
            ).any((version) => version.items.isNotEmpty),
          ),
        );
      },
    );
  }
}

/// Says a new release is ready and installs it, along the top of the
/// window: where the sidebar, and its [UpdateFootBox], is out of sight. It
/// can't be dismissed.
class UpdateBanner extends StatelessWidget {
  const UpdateBanner({super.key});

  @override
  Widget build(BuildContext context) =>
      UpdateOffer(builder: (context, offer) => _Strip(offer: offer));
}

/// Says a new release is ready and installs it, in the sidebar's foot,
/// beside the version, where Claktory shows its own state: until it's
/// installed.
class UpdateFootBox extends StatelessWidget {
  const UpdateFootBox({super.key, this.padding = EdgeInsets.zero});

  /// Around it while it shows.
  final EdgeInsetsGeometry padding;

  @override
  Widget build(BuildContext context) => UpdateOffer(
    builder: (context, offer) => Padding(
      padding: padding,
      child: _FootBox(offer: offer),
    ),
  );
}

/// The offer's buttons: Tell Rivet after a failure, What's new, Update.
List<Widget> _offerButtons(BuildContext context, UpdateOfferView offer) => [
  if (!offer.updating && offer.error != null)
    TellRivet(
      error: offer.error!,
      about: offer.failure != null
          ? "Updating to Claktory ${offer.release} didn't work."
          : 'Updating to Claktory ${offer.release} was undone.',
    ),
  if (offer.news)
    Button(
      label: "What's new",
      onPressed: () => AppScope.openChangelog(context),
    ),
  if (offer.appFirst == null)
    Button(label: offer.action, onPressed: offer.onUpdate, primary: true),
];

/// The offer's lines under its title: who'd be left behind, why it was
/// undone or failed, how far the download is.
List<Widget> _offerNotes(
  UpdateOfferView offer,
  Palette palette,
  TextStyle caption,
) => [
  if (offer.behind case final behind? when offer.appFirst == null)
    Text(behind, style: caption.copyWith(color: palette.textMuted)),
  if (offer.undone.isNotEmpty)
    Text(offer.undone, style: caption.copyWith(color: palette.danger)),
  if (offer.progress case final progress?)
    _Progress(progress: progress, machine: offer.machine),
  if (offer.failure case final failure?)
    Text(failure, style: caption.copyWith(color: palette.danger)),
];

class _Strip extends StatelessWidget {
  const _Strip({required this.offer});

  final UpdateOfferView offer;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final carriesOn = offer.carriesOn;
    // The top of the window, so it drags it like a title bar.
    return WindowDrag(
      child: Container(
        constraints: const BoxConstraints(minHeight: titleBarHeight),
        padding: const EdgeInsets.fromLTRB(Space.xl, Space.s, Space.m, Space.s),
        decoration: BoxDecoration(
          color: palette.sidebar,
          border: Border(bottom: BorderSide(color: palette.hairline)),
        ),
        child: Row(
          children: [
            SizedBox(
              width: Space.l,
              child: Align(
                alignment: Alignment.centerLeft,
                child: offer.updating
                    ? const LiveDot()
                    : Dot(color: palette.signal),
              ),
            ),
            Expanded(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text.rich(
                    TextSpan(
                      children: [
                        TextSpan(
                          text: offer.appFirst ?? '${offer.title}.',
                          style: TextStyles.label.copyWith(color: palette.text),
                        ),
                        if (carriesOn != null)
                          TextSpan(
                            text: ' $carriesOn',
                            style: TextStyles.body.copyWith(
                              color: palette.textMuted,
                            ),
                          ),
                      ],
                    ),
                  ),
                  ..._offerNotes(offer, palette, TextStyles.caption),
                ],
              ),
            ),
            const SizedBox(width: Space.m),
            for (final (index, button) in _offerButtons(
              context,
              offer,
            ).indexed) ...[
              if (index > 0) const SizedBox(width: Space.xs),
              button,
            ],
          ],
        ),
      ),
    );
  }
}

/// The offer in the sidebar's foot: a box with a dot and the title, what
/// becomes of the working agents, and its buttons under them, wrapping
/// where the sidebar is narrow or the text large.
class _FootBox extends StatelessWidget {
  const _FootBox({required this.offer});

  final UpdateOfferView offer;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final carriesOn = offer.carriesOn;
    final buttons = _offerButtons(context, offer);
    return MediaQuery.withClampedTextScaling(
      maxScaleFactor: 2,
      child: Semantics(
        container: true,
        child: Container(
          key: const ValueKey('update-foot-box'),
          padding: const EdgeInsets.all(Space.m),
          decoration: BoxDecoration(
            color: Color.alphaBlend(
              palette.signal.withValues(alpha: 0.08),
              palette.sidebar,
            ),
            borderRadius: BorderRadius.circular(Radii.panel),
            border: Border.all(color: palette.signal.withValues(alpha: 0.24)),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              // The dot on the title's first line, however it wraps.
              Text.rich(
                TextSpan(
                  children: [
                    WidgetSpan(
                      alignment: PlaceholderAlignment.middle,
                      child: Padding(
                        padding: const EdgeInsets.only(right: Space.s),
                        child: offer.updating
                            ? const LiveDot()
                            : Dot(color: palette.signal),
                      ),
                    ),
                    TextSpan(text: offer.title),
                  ],
                ),
                style: type.label.copyWith(
                  color: palette.text,
                  fontWeight: FontWeight.w600,
                ),
              ),
              if (carriesOn != null) ...[
                const SizedBox(height: Space.xs),
                Text(
                  carriesOn,
                  style: type.caption.copyWith(color: palette.textMuted),
                ),
              ],
              ..._offerNotes(offer, palette, type.caption),
              if (buttons.isNotEmpty) ...[
                const SizedBox(height: Space.s),
                Wrap(
                  alignment: WrapAlignment.end,
                  spacing: Space.xs,
                  runSpacing: Space.xs,
                  children: buttons,
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

/// The release an [AppBehindNote] was closed for, while the app runs: not
/// kept, so a relaunch, or a newer release, shows it again.
final _appBehindClosed = ValueNotifier<String?>(null);

/// Forgets a closed [AppBehindNote] between tests.
@visibleForTesting
void resetAppBehindNote() => _appBehindClosed.value = null;

/// Where the update banner goes, on an iPhone or iPad whose app is behind
/// the latest release while its Claktory is up to date ([appBehind]): says
/// so quietly, with no Update, since the app comes from its store. Close
/// puts it away until the app is opened again or a newer release comes.
class AppBehindNote extends StatelessWidget {
  const AppBehindNote({super.key});

  @override
  Widget build(BuildContext context) {
    final scope = AppScope.scope(context);
    final store = scope.backend.workspace;
    return ListenableBuilder(
      listenable: Listenable.merge([store, _appBehindClosed]),
      builder: (context, _) {
        final release = appBehind(store.workspace, scope.appBuild.version);
        if (release == null || _appBehindClosed.value == release) {
          return const SizedBox.shrink();
        }
        final palette = Palette.of(context);
        return Container(
          padding: const EdgeInsets.fromLTRB(
            Space.xl,
            Space.xs,
            Space.s,
            Space.xs,
          ),
          decoration: BoxDecoration(
            color: palette.sidebar,
            border: Border(bottom: BorderSide(color: palette.hairline)),
          ),
          child: Row(
            children: [
              Expanded(
                child: Text(
                  appBehindText(release),
                  style: TextStyles.body.copyWith(color: palette.textMuted),
                ),
              ),
              const SizedBox(width: Space.s),
              GlyphButton(
                label: 'Close',
                active: false,
                onTap: () => _appBehindClosed.value = release,
                glyph: (color) => CloseGlyph(color: color),
              ),
            ],
          ),
        );
      },
    );
  }
}

/// Fetching the app from a Factory on another machine: what it's doing, and
/// while it downloads, a meter and how much has come.
class _Progress extends StatelessWidget {
  const _Progress({required this.progress, required this.machine});

  final UpdateProgress progress;
  final String machine;

  static String _megabytes(int bytes) => (bytes / 1e6).toStringAsFixed(1);

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final where = machine.isEmpty ? 'the other machine' : machine;
    final text = switch (progress.stage) {
      UpdateStage.preparing => 'Getting the app ready on $where…',
      UpdateStage.downloading =>
        'Downloading the app from $where: '
            '${_megabytes(progress.received)} of '
            '${_megabytes(progress.size)} MB',
      UpdateStage.waiting when progress.size == 0 =>
        'Waiting for the connection to $where…',
      UpdateStage.waiting =>
        'Waiting for the connection to $where to carry on: '
            '${_megabytes(progress.received)} of '
            '${_megabytes(progress.size)} MB so far',
      UpdateStage.checking => 'Checking the new app…',
    };
    return Padding(
      padding: const EdgeInsets.only(top: Space.xs),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (progress.size > 0 &&
              progress.stage != UpdateStage.preparing &&
              progress.stage != UpdateStage.checking) ...[
            Container(
              width: 48,
              height: 4,
              alignment: Alignment.centerLeft,
              decoration: BoxDecoration(
                color: palette.selected,
                borderRadius: BorderRadius.circular(2),
              ),
              child: FractionallySizedBox(
                widthFactor: progress.fraction,
                heightFactor: 1,
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    color: palette.signal,
                    borderRadius: BorderRadius.circular(2),
                  ),
                ),
              ),
            ),
            const SizedBox(width: Space.s),
          ],
          Flexible(
            child: Text(
              text,
              style: TextStyles.caption.copyWith(
                color: palette.textMuted,
                fontFeatures: const [FontFeature.tabularFigures()],
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// The Android app's check for a new version of itself
/// (android_app_updates.dart), for what's below it to show
/// ([AndroidUpdateNotice]): read as the app starts and each time it comes
/// back to the front, never polled or kept. Off outside a release build on
/// Android, where it finds nothing.
class AndroidAppUpdateHost extends StatefulWidget {
  const AndroidAppUpdateHost({super.key, required this.child});

  final Widget child;

  /// The check, where there is one.
  static AndroidAppUpdates? of(BuildContext context) => context
      .dependOnInheritedWidgetOfExactType<_AndroidAppUpdatesScope>()
      ?.notifier;

  /// Makes the check in tests in place of the real one.
  @visibleForTesting
  static AndroidAppUpdates Function()? debugMake;

  @override
  State<AndroidAppUpdateHost> createState() => _AndroidAppUpdateHostState();
}

class _AndroidAppUpdateHostState extends State<AndroidAppUpdateHost>
    with WidgetsBindingObserver {
  late final _updates =
      (AndroidAppUpdateHost.debugMake ?? AndroidAppUpdates.new)();

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    unawaited(_updates.refresh());
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) unawaited(_updates.refresh());
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _updates.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) =>
      _AndroidAppUpdatesScope(notifier: _updates, child: widget.child);
}

class _AndroidAppUpdatesScope extends InheritedNotifier<AndroidAppUpdates> {
  const _AndroidAppUpdatesScope({
    required super.notifier,
    required super.child,
  });
}

/// What [AndroidUpdateNotice] says: with this app's own version when it's
/// stamped, since in Settings it sits under the Claktory's.
String androidUpdateText(String appVersion) =>
    RegExp(r'^v\d').hasMatch(appVersion)
    ? 'This app is $appVersion. A new version is available.'
    : 'A new version of this app is available.';

/// On Android, while a newer build of this app is out that works with the
/// Claktory it shows: says so, with Download, which opens its download page
/// in the browser (nothing installs by itself). Nothing otherwise.
class AndroidUpdateNotice extends StatefulWidget {
  const AndroidUpdateNotice({super.key, this.padding = EdgeInsets.zero});

  /// Around it, only when it shows.
  final EdgeInsetsGeometry padding;

  /// Opens a page in tests in place of the browser.
  @visibleForTesting
  static Future<bool> Function(Uri)? debugOpen;

  @override
  State<AndroidUpdateNotice> createState() => _AndroidUpdateNoticeState();
}

class _AndroidUpdateNoticeState extends State<AndroidUpdateNotice> {
  /// The browser didn't open the page, since the last tap.
  var _failed = false;

  /// Asking the browser to open it.
  var _opening = false;

  Future<void> _open(AndroidAppUpdate offer) async {
    setState(() {
      _failed = false;
      _opening = true;
    });
    final opened = await openAndroidAppUpdatePage(
      page: offer.page,
      open: AndroidUpdateNotice.debugOpen,
    );
    if (!mounted) return;
    setState(() {
      _opening = false;
      _failed = !opened;
    });
  }

  @override
  Widget build(BuildContext context) {
    final updates = AndroidAppUpdateHost.of(context);
    if (updates == null) return const SizedBox.shrink();
    final store = AppScope.of(context).workspace;
    return ListenableBuilder(
      listenable: store,
      builder: (context, _) {
        final offer = androidAppUpdate(
          latest: updates.latest,
          installedVersionCode: updates.installedVersionCode,
          backendVersion: store.workspace.version,
        );
        if (offer == null) return const SizedBox.shrink();
        final palette = Palette.of(context);
        final type = TypeScale.of(context);
        return Padding(
          padding: widget.padding,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              ActionLine(
                lead: Text(
                  androidUpdateText(AppScope.scope(context).appBuild.version),
                  style: type.body.copyWith(color: palette.text),
                ),
                action: Button(
                  label: _opening ? 'Opening…' : 'Download',
                  onPressed: _opening ? null : () => unawaited(_open(offer)),
                ),
              ),
              if (_failed)
                Text(
                  "Couldn't open the download page. Try again.",
                  style: type.caption.copyWith(color: palette.danger),
                ),
            ],
          ),
        );
      },
    );
  }
}
