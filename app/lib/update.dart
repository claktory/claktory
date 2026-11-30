import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart' show defaultTargetPlatform, immutable;
import 'package:flutter/widgets.dart';

import 'android/android_app_updates.dart';
import 'app_source.dart';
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
import 'mobile/device.dart' show Idiom, deviceCapabilities;
import 'mobile/scroll_fade.dart' show ScrollsWithFade;
import 'rail.dart' show Claktory, ClaktoriesScope;
import 'scope.dart';
import 'state.dart' show WorkspaceStore;
import 'tell_rivet.dart';
import 'tunnel_client.dart' show TunnelPath;
import 'usage_wait.dart';
import 'windows_caption.dart' show CaptionGap;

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
/// it, or this app is where Update replaces it ([replacesItself]). A
/// phone's, tablet's or Android app's behind it, with nothing for the
/// Claktory to install, isn't an update to offer: its app comes from its
/// store or its download page ([appBehind], [AndroidUpdateNotice]).
bool updateOffered(Workspace workspace, String appVersion) =>
    restartsBackend(workspace) ||
    (replacesItself && isNewer(workspace.latestRelease, appVersion));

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
///
/// [install] asks the Claktory to install, with the app's path ('' unless
/// this Mac's own app is replaced there): InstallUpdate, or an agent's
/// request approved (DecideUpdateRequest), which installs the same way.
Future<bool> installLatest(
  AppScope scope,
  Workspace workspace, {
  void Function(UpdateProgress?)? onProgress,
  bool app = true,
  Future<void> Function(String appPath)? install,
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
    install: install ?? scope.backend.installUpdate,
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
  required Future<void> Function(String appPath) install,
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
    await install(!remote && appOlder ? build.bundlePath : '');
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

/// The title of an offer that updates only this app.
const appOnlyReadyText = 'A new version of this app is ready';

/// The title of an offer this device's app has to go first for.
const appFirstTitle = 'Update this app first';

/// How long before this app opened an update recorded done
/// ([Workspace.lastUpdate]) can have started to be the one that closed it.
const updateRecordShownFor = Duration(minutes: 15);

/// How long the box says this app closes and opens again before it quits
/// for its update, so a window going is expected.
const updateCloseNotice = Duration(milliseconds: 1500);

/// What Update does to the Claktory, and to the agents at work there
/// ([working], their names in the order they show).
String claktoryRestartsText(List<String> working) => switch (working) {
  [] => 'Restarts. Agents pause a few seconds, then carry on.',
  [final one] => 'Restarts. $one is working and carries on after the update.',
  [final first, ...final rest] =>
    'Restarts. $first and ${rest.length} '
        '${rest.length == 1 ? 'other' : 'others'} are working and carry on '
        'after the update.',
};

/// The Claktory an update restarts, by the computer it runs on: "Claktory
/// on this Mac" in the app on that computer, else "Claktory on Studio";
/// with [version], "Claktory v0.1.32 on Studio".
String claktoryOn(Backend backend, {String? version}) =>
    'Claktory${version == null ? '' : ' $version'} on '
    '${claktoryComputer(backend)}';

/// The computer [backend]'s Claktory runs on: "this Mac" in the app on that
/// computer, else its name, "Studio".
String claktoryComputer(Backend backend) {
  // A phone or tablet runs no Claktory of its own.
  if (backend.target == null && replacesItself) return 'this $_thisComputer';
  final machine = backend.workspace.workspace.remote.machine;
  return machine.isNotEmpty ? machine : claktoryName(backend);
}

/// What every device says while its Claktory restarts for an update
/// ([Workspace.updateRestart]), in place of Reconnecting…; null while it
/// isn't.
String? updateRestartText(Backend backend) =>
    backend.workspace.workspace.hasUpdateRestart()
    ? '${claktoryOn(backend)} is restarting for an update…'
    : null;

/// This computer, as an update's words call it.
String get _thisComputer => switch (defaultTargetPlatform) {
  TargetPlatform.macOS => 'Mac',
  TargetPlatform.windows => 'PC',
  _ => 'computer',
};

/// Where this device's app comes from when Update doesn't change it: its
/// store, or Android's download page ([source] null until the app knows,
/// and on a build from none, when it names both of Apple's).
String appComesFrom(AppSource? source) => switch (source) {
  AppSource.testFlight => 'TestFlight',
  AppSource.googlePlay => 'Google Play',
  AppSource.website => 'claktory.com/android',
  AppSource.appStore => 'the App Store',
  null => !updatesHere ? 'claktory.com/android' : 'the App Store or TestFlight',
};

/// What an update touches, for the glyph its row shows.
enum UpdateThing {
  /// The Claktory it restarts.
  claktory,

  /// This device's app.
  app,

  /// Another device, left behind.
  device,

  /// Another Claktory this app opens, left behind.
  otherClaktory,

  /// A computer agents work on, its worker updated after the Claktory.
  computer,
}

/// Where one thing is while the update runs.
enum UpdateRowState { ready, waiting, underWay, done }

/// One thing an update touches, and what happens to it: a row of the box,
/// the drawer's and Settings' Version.
@immutable
class UpdateRow {
  const UpdateRow(
    this.thing,
    this.name,
    this.says, {
    this.state = UpdateRowState.ready,
    this.signal = false,
    this.progress,
    this.platform = '',
    this.showLine = false,
  });

  final UpdateThing thing;

  /// "Claktory on Studio", "This app", "Ana's iPad".
  final String name;

  /// What happens to it: "Restarts. Agents pause a few seconds, then carry
  /// on."
  final String says;
  final UpdateRowState state;

  /// What the person has to do, its glyph in signal.
  final bool signal;

  /// The app's download from another computer, while it runs.
  final UpdateProgress? progress;

  /// A device's system ("ipados"), for its glyph.
  final String platform;

  /// A computer whose worker needs a line run there: Show the line…, to
  /// Settings → Computers, where the line is.
  final bool showLine;
}

/// Where an update stands, as the box shows it.
enum UpdatePhase {
  /// On offer, Update not pressed.
  ready,

  /// Update pressed: installing, the Claktory restarting, the app
  /// downloading.
  updating,

  /// This app quits for its update in a moment.
  closing,

  /// It worked.
  done,

  /// The new version didn't start, so the Claktory went back.
  wentBack,
}

/// [computer]'s row before and while the Claktory updates: its worker
/// updates itself afterwards, or needs a line run there.
UpdateRow _computerBefore(
  Computer computer, {
  UpdateRowState state = UpdateRowState.ready,
}) => UpdateRow(
  UpdateThing.computer,
  computer.name,
  computer.updatesItself
      ? 'Updates by itself afterwards.'
      : 'Needs one line run there afterwards. Its agents keep working '
            'meanwhile.',
  state: state,
);

/// [computer]'s row once the Claktory is on [version]: updated, updating,
/// waiting to, or its line to run; nothing for one whose version isn't
/// known.
UpdateRow? _computerAfter(Computer computer, String version) {
  if (computer.version.isEmpty) return null;
  if (computer.updatingTo.isNotEmpty) {
    return UpdateRow(
      UpdateThing.computer,
      computer.name,
      'Updating to ${computer.updatingTo}…',
      state: UpdateRowState.underWay,
    );
  }
  if (compareVersions(computer.version, version) >= 0) {
    return UpdateRow(
      UpdateThing.computer,
      computer.name,
      computer.updatesItself ? 'Updated itself.' : 'Is $version too.',
      state: UpdateRowState.done,
    );
  }
  if (computer.updateCommand.isNotEmpty || !computer.updatesItself) {
    return UpdateRow(
      UpdateThing.computer,
      computer.name,
      'Run one line there to update it. Its agents keep working meanwhile.',
      signal: true,
      showLine: true,
    );
  }
  return UpdateRow(
    UpdateThing.computer,
    computer.name,
    "Updates by itself when it's next online.",
    state: UpdateRowState.waiting,
  );
}

/// Why the Claktory went back ([Workspace.updateError]): its first
/// sentence says what happened, which the box says in its own words, then
/// the reason; words that don't start so are all reason.
({bool keptStopping, String reason}) wentBackReason(String error) {
  final cut = error.indexOf('. ');
  final first = cut < 0 ? error : error.substring(0, cut);
  final keptStopping = first.contains('kept stopping');
  if (!keptStopping && !first.contains("didn't start")) {
    return (keptStopping: false, reason: error);
  }
  return (
    keptStopping: keptStopping,
    reason: cut < 0 ? '' : error.substring(cut + 2).trim(),
  );
}

/// What a download from another computer is doing, in an update's row.
String updateProgressText(UpdateProgress progress, String machine) {
  String mb(int bytes) => (bytes / 1e6).toStringAsFixed(1);
  final where = machine.isEmpty ? 'the other computer' : machine;
  return switch (progress.stage) {
    UpdateStage.preparing => 'Getting it ready on $where…',
    UpdateStage.downloading =>
      'Downloading: ${mb(progress.received)} of ${mb(progress.size)} MB',
    UpdateStage.waiting when progress.size == 0 =>
      'Waiting for the connection to $where…',
    UpdateStage.waiting =>
      'Waiting for the connection to $where to carry on: '
          '${mb(progress.received)} of ${mb(progress.size)} MB so far',
    UpdateStage.checking => 'Checking it…',
  };
}

/// What Update is doing for one Claktory, shared by every place that
/// offers it (the strip, the sidebar's box, Settings' Version row), so
/// Update in one shows as under way in all of them.
class UpdateRun extends ChangeNotifier {
  UpdateRun._(Backend backend)
    : _connected = backend.connected,
      _store = backend.workspace,
      _backend = backend {
    _connected.addListener(_reconnected);
    _seen = _store.workspace.version;
    _store.addListener(_versionChanged);
    _recorded();
  }

  static final _runs = Expando<UpdateRun>();

  /// [backend]'s.
  static UpdateRun of(Backend backend) =>
      _runs[backend] ??= UpdateRun._(backend);

  final ValueNotifier<bool> _connected;
  final WorkspaceStore _store;

  /// The Claktory's version as last seen.
  var _seen = '';

  /// The version Update was pressed for here, until it's running.
  var _target = '';

  ({String from, String to, bool here})? _done;

  /// The Claktory came back newer while this app ran, or just before it
  /// opened (this app replaced by the update): [here] when Update was
  /// pressed on this device. Shown until [closeDone].
  ({String from, String to, bool here})? get done => _done;

  /// When this app started, about: an update recorded as done just before
  /// is the one that replaced it.
  final _opened = DateTime.now();

  /// The update record already shown as done, by when it started.
  var _recordShown = 0;

  /// Close, or What's new, on the done box.
  void closeDone() {
    if (_done == null) return;
    _set(() => _done = null);
  }

  var _closing = false;

  /// This app quits for its update in a moment ([updateCloseNotice]).
  bool get closing => _closing;

  void _versionChanged() {
    _recorded();
    final version = _store.workspace.version;
    // Between connections the Workspace may say nothing yet.
    if (version.isEmpty) return;
    final seen = _seen;
    _seen = version;
    if (seen.isEmpty || !isNewer(version, seen)) return;
    _restartTimeout?.cancel();
    _restartTimeout = null;
    final here = _target.isNotEmpty && compareVersions(version, _target) >= 0;
    _set(() {
      _done = (from: seen, to: version, here: here);
      if (here) _target = '';
      if (!_installing) _updating = false;
    });
  }

  /// An update recorded done ([Workspace.lastUpdate]) that started shortly
  /// before this app opened: this app was closed for it, so it's shown as
  /// done once here.
  void _recorded() {
    final workspace = _store.workspace;
    if (!workspace.hasLastUpdate()) return;
    final record = workspace.lastUpdate;
    final started = record.startedMs.toInt();
    if (record.doneMs == 0 ||
        started == _recordShown ||
        _done != null ||
        _updating ||
        record.to != workspace.version) {
      return;
    }
    final before = _opened.millisecondsSinceEpoch - started;
    if (before < 0 || before > updateRecordShownFor.inMilliseconds) return;
    _recordShown = started;
    _seen = workspace.version;
    _set(
      () => _done = (
        from: record.from,
        to: record.to,
        here: record.byDeviceId == _backend.deviceId,
      ),
    );
  }

  final Backend _backend;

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

  /// Installs the latest release ([installLatest], through [install] when
  /// given), quitting this app when it's being replaced.
  Future<void> update(
    AppScope scope,
    Workspace workspace, {
    Future<void> Function(String appPath)? install,
  }) async {
    final restarts = restartsBackend(workspace);
    _set(() {
      _updating = true;
      _failure = null;
      _failureDetail = null;
      _progress = null;
      _done = null;
      _target = restarts ? offeredBackend(workspace) : '';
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
        install: install,
      );
    } on Exception catch (failure) {
      _set(() {
        _updating = false;
        _target = '';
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
      // backend on this Mac, or by the swap it just started. The box says
      // so first, so the window going is expected.
      _set(() => _closing = true);
      await Future<void>.delayed(updateCloseNotice);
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

/// The update as every place shows it ([UpdateOffer]): a title, a row per
/// thing it touches (above a hairline, what Update changes; under it,
/// dimmed, what it doesn't, and what that means), and what to press.
class UpdateOfferView {
  const UpdateOfferView({
    required this.release,
    required this.phase,
    required this.title,
    required this.rows,
    required this.onUpdate,
    this.behind = const [],
    this.notes = const [],
    this.sentence = '',
    this.failure,
    this.failureDetail,
    this.news = false,
    this.appFirst,
    this.onClose,
  });

  final String release;
  final UpdatePhase phase;

  /// "Claktory v0.1.32 is ready", "Updating to Claktory v0.1.32…",
  /// "Claktory on this Mac is now v0.1.32".
  final String title;

  /// What Update changes, and while it runs, where each is.
  final List<UpdateRow> rows;

  /// What it leaves as it is, dimmed under a hairline.
  final List<UpdateRow> behind;

  /// Lines under the rows: why it went back, and how.
  final List<String> notes;

  /// What the strip says after the title: what Update restarts.
  final String sentence;

  /// Update, or Try again; null while it's under way.
  final VoidCallback? onUpdate;

  /// Close on the done box.
  final VoidCallback? onClose;

  /// Why the last Update didn't work, as the person reads it.
  final String? failure;

  /// [failure] whole, or why it went back, for Rivet.
  final String? failureDetail;

  /// The changelog says what the update brings, so What's new can show it.
  final bool news;

  /// This device's app has to go first ([appFirstTitle]): there's no
  /// Update, only its store.
  final String? appFirst;

  bool get updating =>
      phase == UpdatePhase.updating || phase == UpdatePhase.closing;

  /// The row under way, while the update runs.
  UpdateRow? get underWay => [
    for (final row in rows)
      if (row.state == UpdateRowState.underWay) row,
  ].firstOrNull;
}

/// The update on offer, under way or just done, built by [builder] where
/// it shows; nothing otherwise. Each place reads the same [UpdateRun].
class UpdateOffer extends StatefulWidget {
  const UpdateOffer({super.key, required this.builder});

  final Widget Function(BuildContext context, UpdateOfferView offer) builder;

  @override
  State<UpdateOffer> createState() => _UpdateOfferState();
}

class _UpdateOfferState extends State<UpdateOffer> {
  UpdateRun? _run;
  AppSource? _source;

  @override
  void initState() {
    super.initState();
    if (!replacesItself) {
      unawaited(
        appSource().then((source) {
          if (mounted && source != _source) setState(() => _source = source);
        }),
      );
    }
  }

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
    final claktories = ClaktoriesScope.of(context);
    return ListenableBuilder(
      listenable: Listenable.merge([store, run, ?claktories]),
      builder: (context, _) {
        final offer = updateOfferView(
          scope: scope,
          workspace: store.workspace,
          run: run,
          source: _source,
          others: [
            for (final claktory in claktories?.all ?? const <Claktory>[])
              if (!identical(claktory.backend, scope.backend))
                (
                  name: claktoryOn(claktory.backend),
                  version: claktory.backend.workspace.workspace.version,
                ),
          ],
        );
        return offer == null
            ? const SizedBox.shrink()
            : widget.builder(context, offer);
      },
    );
  }
}

/// The update to show for [workspace]'s Claktory, as [run] stands; null
/// while there's none to offer, under way or just done. [others] are the
/// other Claktories this app opens, which an update of the app could leave
/// behind.
UpdateOfferView? updateOfferView({
  required AppScope scope,
  required Workspace workspace,
  required UpdateRun run,
  AppSource? source,
  List<({String name, String version})> others = const [],
}) {
  final release = workspace.latestRelease;
  final appVersion = scope.appBuild.version;
  final claktory = claktoryOn(scope.backend);
  final restarts = restartsBackend(workspace);
  final appOlder = replacesItself && isNewer(release, appVersion);
  final appOnly = !restarts && appOlder;
  final news = newVersions(
    workspace,
    appVersion,
  ).any((version) => version.items.isNotEmpty);
  void update() => unawaited(run.update(scope, workspace));

  final record = workspace.hasLastUpdate() ? workspace.lastUpdate : null;
  if (run.done case final done? when !run.updating) {
    // Updated from another device, this Mac's app still older: it's next.
    final by = record != null && record.to == done.to ? record.by : '';
    if (!done.here &&
        by.isNotEmpty &&
        replacesItself &&
        isNewer(done.to, appVersion)) {
      return UpdateOfferView(
        release: done.to,
        phase: UpdatePhase.ready,
        title: '$claktory was updated from $by. This app is next.',
        rows: const [
          UpdateRow(
            UpdateThing.app,
            'This app',
            'Closes and opens again by itself. Agents keep working.',
          ),
        ],
        failure: run.failure,
        failureDetail: run.failureDetail,
        news: news,
        onUpdate: update,
      );
    }
    return UpdateOfferView(
      release: done.to,
      phase: UpdatePhase.done,
      title: done.here
          ? '$claktory is now ${done.to}'
          : '$claktory updated to ${done.to}',
      rows: [
        if (replacesItself && appVersion == done.to)
          UpdateRow(
            UpdateThing.app,
            'This app',
            'Is ${done.to} too.',
            state: UpdateRowState.done,
          ),
        for (final computer in workspace.computers)
          ?_computerAfter(computer, done.to),
      ],
      news: news,
      onUpdate: null,
      onClose: run.closeDone,
    );
  }

  // Restarting for an update started on another device: under way here
  // too, its Claktory's row the only one.
  final restartingElsewhere = !run.updating && workspace.hasUpdateRestart();
  final offered = updateOffered(workspace, appVersion);
  if (!offered && !run.updating && !restartingElsewhere) return null;

  final working = [
    for (final agent in workspace.agents)
      // One waiting out its usage limits isn't busy: it waits again after
      // the restart, as it would have.
      if (atWork(agent)) agent.name,
  ];
  final machine = workspace.remote.machine.isNotEmpty
      ? workspace.remote.machine
      : scope.backend.target?.label ?? '';

  // The computers agents work on whose workers the update leaves older,
  // once each has said its version.
  final behindComputers = [
    for (final computer in workspace.computers)
      if (restarts &&
          computer.version.isNotEmpty &&
          isNewer(offeredBackend(workspace), computer.version))
        computer,
  ];

  final thisDevice = scope.backend.deviceId;
  final fromWhere = appComesFrom(source);
  final appFromStore = !replacesItself && isNewer(release, appVersion);
  final leftOut = [
    for (final other in others)
      if (appOlder && mismatch(release, other.version) == Mismatch.backendOlder)
        other.name,
  ];
  // What Update leaves as it is, under the hairline, from the offer
  // through the update.
  final behind = [
    if (appFromStore)
      UpdateRow(
        UpdateThing.app,
        'This app',
        'Not changed by Update. Its new version comes from $fromWhere.',
      ),
    for (final device in leftBehind(workspace, thisDevice))
      UpdateRow(
        UpdateThing.device,
        device.name,
        "Won't connect until its app is updated.",
        platform: device.platform,
      ),
    for (final name in leftOut)
      UpdateRow(
        UpdateThing.otherClaktory,
        name,
        "Won't open in this app until it's updated too.",
      ),
  ];

  if (restartingElsewhere) {
    final restart = workspace.updateRestart;
    return UpdateOfferView(
      release: restart.to,
      phase: UpdatePhase.updating,
      title: 'Updating to Claktory ${restart.to}…',
      rows: [
        UpdateRow(
          UpdateThing.claktory,
          claktory,
          'Restarting…',
          state: UpdateRowState.underWay,
        ),
        for (final computer in behindComputers)
          _computerBefore(computer, state: UpdateRowState.waiting),
      ],
      onUpdate: null,
    );
  }

  if (run.updating) {
    final progress = run.progress;
    final backendDone =
        progress != null &&
        compareVersions(workspace.version, offeredBackend(workspace)) >= 0;
    return UpdateOfferView(
      release: release,
      phase: run.closing ? UpdatePhase.closing : UpdatePhase.updating,
      title: appOnly
          ? 'Updating this app to $release…'
          : 'Updating to Claktory $release…',
      rows: run.closing
          ? [
              const UpdateRow(
                UpdateThing.app,
                'This app',
                'Closes and opens again in a moment.',
                state: UpdateRowState.underWay,
              ),
              if (restarts)
                UpdateRow(
                  UpdateThing.claktory,
                  claktory,
                  'Restarts meanwhile. Agents carry on.',
                  state: UpdateRowState.waiting,
                ),
              for (final computer in behindComputers)
                _computerBefore(computer, state: UpdateRowState.waiting),
            ]
          : [
              if (restarts)
                UpdateRow(
                  UpdateThing.claktory,
                  claktory,
                  backendDone ? 'Restarted.' : 'Restarting…',
                  state: backendDone
                      ? UpdateRowState.done
                      : progress != null
                      ? UpdateRowState.waiting
                      : UpdateRowState.underWay,
                ),
              if (appOlder)
                progress != null
                    ? UpdateRow(
                        UpdateThing.app,
                        'This app',
                        updateProgressText(progress, machine),
                        state: UpdateRowState.underWay,
                        progress: progress,
                      )
                    : UpdateRow(
                        UpdateThing.app,
                        'This app',
                        'Closes and opens again by itself.',
                        state: restarts
                            ? UpdateRowState.waiting
                            : UpdateRowState.underWay,
                      ),
              for (final computer in behindComputers)
                _computerBefore(computer, state: UpdateRowState.waiting),
            ],
      behind: behind,
      onUpdate: null,
    );
  }

  final undone = workspace.updateError;
  if (undone.isNotEmpty) {
    final where = scope.backend.target == null && replacesItself
        ? 'this $_thisComputer'
        : machine.isNotEmpty
        ? machine
        : claktoryName(scope.backend);
    final (:keptStopping, :reason) = wentBackReason(undone);
    return UpdateOfferView(
      release: release,
      phase: UpdatePhase.wentBack,
      title: '$claktory went back to ${workspace.version}',
      rows: const [],
      notes: [
        "$release ${keptStopping ? 'kept stopping' : "didn't start"}, so "
            '$where went back to the version before. Your agents keep '
            'working on ${workspace.version}.',
        if (reason.isNotEmpty) reason,
      ],
      failureDetail: undone,
      news: false,
      onUpdate: update,
    );
  }

  final appFirst = cantFollowUpdate(
    workspace,
    thisDevice: thisDevice,
    appVersion: appVersion,
    replacesApp: replacesItself,
  );
  if (appFirst) {
    return UpdateOfferView(
      release: release,
      phase: UpdatePhase.ready,
      title: appFirstTitle,
      appFirst: appFirstTitle,
      rows: [
        UpdateRow(
          UpdateThing.app,
          'This app',
          'Update it first, from $fromWhere. '
              "${claktoryOn(scope.backend, version: release)} won't work with "
              'this version.',
          signal: true,
        ),
      ],
      behind: [
        UpdateRow(
          UpdateThing.claktory,
          claktory,
          'Can update once this app has $release.',
        ),
      ],
      onUpdate: null,
    );
  }

  return UpdateOfferView(
    release: release,
    phase: UpdatePhase.ready,
    title: appOnly ? appOnlyReadyText : updateReadyText(release),
    rows: [
      if (restarts)
        UpdateRow(
          UpdateThing.claktory,
          claktory,
          claktoryRestartsText(working),
        ),
      if (appOlder)
        UpdateRow(
          UpdateThing.app,
          'This app',
          restarts
              ? 'Closes and opens again by itself.'
              : 'Closes and opens again by itself. Agents keep working.',
        ),
      for (final computer in behindComputers) _computerBefore(computer),
    ],
    behind: behind,
    sentence: switch ((restarts, appOlder, appFromStore)) {
      (false, _, _) => 'Update restarts only this app. Agents keep working.',
      (true, true, _) => 'Update restarts $claktory and this app.',
      (true, false, true) =>
        'Update restarts $claktory. This app comes from $fromWhere.',
      (true, false, false) => 'Update restarts $claktory.',
    },
    failure: run.failure,
    failureDetail: run.failureDetail,
    news: news,
    onUpdate: update,
  );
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
/// installed, and that it was.
class UpdateFootBox extends StatelessWidget {
  const UpdateFootBox({super.key, this.padding = EdgeInsets.zero});

  /// Around it while it shows.
  final EdgeInsetsGeometry padding;

  @override
  Widget build(BuildContext context) => UpdateOffer(
    builder: (context, offer) => Padding(
      padding: padding,
      child: UpdateBox(offer: offer),
    ),
  );
}

/// The offer's buttons, as the update stands: its store when this app
/// goes first; Update (or Try again after a failure, with Ask Rivet to
/// fix); after it went back, Ask Rivet to fix first; once done, Close and
/// What's new.
List<Widget> updateButtons(BuildContext context, UpdateOfferView offer) {
  void whatsNew() {
    offer.onClose?.call();
    AppScope.openChangelog(context);
  }

  return switch (offer.phase) {
    UpdatePhase.updating || UpdatePhase.closing => const [],
    UpdatePhase.done => [
      if (offer.news) ...[
        Button(label: 'Close', onPressed: offer.onClose),
        Button(label: "What's new", onPressed: whatsNew, primary: true),
      ] else
        Button(label: 'Close', onPressed: offer.onClose, primary: true),
    ],
    UpdatePhase.wentBack => [
      Button(label: 'Try again', onPressed: offer.onUpdate, filled: true),
      TellRivet(
        error: offer.failureDetail ?? '',
        about: '${offer.title}.',
        primary: true,
      ),
    ],
    UpdatePhase.ready when offer.appFirst != null => [
      if (!updatesHere)
        const _AndroidDownload()
      else
        const AppSourceButton(primary: true),
    ],
    UpdatePhase.ready => [
      if (offer.failure != null)
        TellRivet(
          error: offer.failureDetail ?? offer.failure!,
          about: "Updating to Claktory ${offer.release} didn't work.",
        ),
      if (offer.news)
        Button(
          label: "What's new",
          onPressed: () => AppScope.openChangelog(context),
        ),
      Button(
        label: offer.failure != null ? 'Try again' : 'Update',
        onPressed: offer.onUpdate,
        primary: true,
      ),
    ],
  };
}

/// Android's Download for this app's new version: its download page in
/// the browser.
class _AndroidDownload extends StatefulWidget {
  const _AndroidDownload();

  @override
  State<_AndroidDownload> createState() => _AndroidDownloadState();
}

class _AndroidDownloadState extends State<_AndroidDownload> {
  var _opening = false;

  /// The last tap's page didn't open.
  var _failed = false;

  Future<void> _download() async {
    setState(() {
      _opening = true;
      _failed = false;
    });
    final opened = await openAndroidAppUpdatePage(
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
    final button = Button(
      label: _opening ? 'Opening…' : 'Download',
      primary: true,
      onPressed: _opening ? null : () => unawaited(_download()),
    );
    if (!_failed) return button;
    final type = TypeScale.of(context);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.end,
      children: [
        button,
        const SizedBox(height: Space.xs),
        Text(
          "Couldn't open the download page. Try again.",
          style: type.caption.copyWith(color: Palette.of(context).danger),
        ),
      ],
    );
  }
}

/// [row]'s glyph: what it is, or, while the update runs, where it is.
Widget _rowGlyph(UpdateRow row, Palette palette, double size) {
  final color = row.signal
      ? palette.signal
      : row.state == UpdateRowState.waiting
      ? palette.textFaint
      : palette.textMuted;
  return switch (row.state) {
    UpdateRowState.underWay => SizedBox.square(
      dimension: size,
      child: const Center(child: LiveDot()),
    ),
    UpdateRowState.done => ExtensionGlyph(
      icon: 'check',
      name: '',
      color: palette.text,
      size: size,
    ),
    _ => ExtensionGlyph(
      icon: switch (row.thing) {
        UpdateThing.claktory || UpdateThing.otherClaktory => 'monitor',
        UpdateThing.computer => 'server',
        UpdateThing.app => _thisAppGlyph,
        UpdateThing.device => switch (row.platform) {
          'ipados' => 'tablet',
          'ios' || 'android' => 'smartphone',
          _ => 'laptop-minimal',
        },
      },
      name: '',
      color: color,
      size: size,
    ),
  };
}

/// [thing]'s glyph where no update runs, such as Settings → Version.
Widget updateThingGlyph(
  UpdateThing thing,
  Palette palette, {
  double size = 18,
}) => _rowGlyph(UpdateRow(thing, '', ''), palette, size);

/// This app's glyph: the device it runs on.
String get _thisAppGlyph => switch (defaultTargetPlatform) {
  TargetPlatform.iOS when deviceCapabilities.idiom == Idiom.pad => 'tablet',
  TargetPlatform.iOS || TargetPlatform.android => 'smartphone',
  _ => 'panels-top-left',
};

/// One thing the update touches: its glyph, its name, and what happens to
/// it under the name; a download's meter under that while it runs.
class UpdateRowView extends StatelessWidget {
  const UpdateRowView({super.key, required this.row, this.dimmed = false});

  final UpdateRow row;

  /// Under the hairline: what Update leaves as it is.
  final bool dimmed;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final waiting = dimmed || row.state == UpdateRowState.waiting;
    final glyph = 16 * MediaQuery.textScalerOf(context).scale(14) / 14;
    final progress = row.progress;
    // Read as one line, but for its Show the line…, which stays a button
    // of its own.
    return Semantics(
      container: true,
      label: row.showLine ? null : '${row.name}. ${row.says}',
      excludeSemantics: !row.showLine,
      child: Padding(
        padding: const EdgeInsets.only(top: Space.s),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Padding(
              padding: const EdgeInsets.only(top: 1),
              child: _rowGlyph(row, palette, glyph.clamp(16, 28)),
            ),
            const SizedBox(width: Space.s),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    row.name,
                    style: type.label.copyWith(
                      color: waiting ? palette.textMuted : palette.text,
                    ),
                  ),
                  Text(
                    row.says,
                    style: type.caption.copyWith(
                      color: waiting ? palette.textFaint : palette.textMuted,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                  if (row.showLine)
                    Padding(
                      padding: const EdgeInsets.only(top: Space.xs),
                      child: Button(
                        label: 'Show the line…',
                        filled: true,
                        onPressed: () =>
                            AppScope.openSettingsAt(context, 'computers'),
                      ),
                    ),
                  if (progress != null &&
                      progress.size > 0 &&
                      progress.stage != UpdateStage.preparing &&
                      progress.stage != UpdateStage.checking)
                    Padding(
                      padding: const EdgeInsets.only(top: Space.xs),
                      child: Container(
                        height: 3,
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
                              color: palette.text,
                              borderRadius: BorderRadius.circular(2),
                            ),
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// The update's rows: what it changes, then, under a hairline and dimmed,
/// what it leaves as it is; then its notes and why it failed.
class UpdateRows extends StatelessWidget {
  const UpdateRows({super.key, required this.offer, this.foldBehind = false});

  final UpdateOfferView offer;

  /// What Update leaves as it is, each a caption line of its own ("This
  /// app · Not changed by Update…"), so a short phone's box keeps to its
  /// own rows.
  final bool foldBehind;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        for (final row in offer.rows) UpdateRowView(row: row),
        if (offer.behind.isNotEmpty) ...[
          if (offer.rows.isNotEmpty)
            Container(
              height: 1,
              margin: const EdgeInsets.only(top: Space.s),
              color: palette.hairline,
            ),
          for (final row in offer.behind)
            if (foldBehind)
              Padding(
                padding: const EdgeInsets.only(top: Space.xs),
                child: Text(
                  '${row.name} · ${row.says}',
                  style: type.caption.copyWith(color: palette.textFaint),
                ),
              )
            else
              UpdateRowView(row: row, dimmed: true),
        ],
        for (final (index, note) in offer.notes.indexed)
          Padding(
            padding: const EdgeInsets.only(top: Space.xs),
            child: Text(
              note,
              style: type.caption.copyWith(
                color: index == 0 ? palette.textMuted : palette.textFaint,
              ),
            ),
          ),
        if (offer.failure case final failure?)
          Padding(
            padding: const EdgeInsets.only(top: Space.xs),
            child: Text(
              failure,
              style: type.caption.copyWith(color: palette.danger),
            ),
          ),
      ],
    );
  }
}

/// The share of the window's height the box takes at most: in a short
/// window its rows scroll inside it, its title and buttons in sight.
const updateBoxShare = 0.4;

/// The update in a box of its own, the sidebar's foot's and a phone
/// drawer's: a dot and its title, its rows, its buttons under them,
/// wrapping where the sidebar is narrow or the text large. Tinted in
/// signal while it's on offer or runs, in danger once it went back, and
/// plain once it's done.
class UpdateBox extends StatelessWidget {
  const UpdateBox({super.key, required this.offer, this.foldBehind = false});

  final UpdateOfferView offer;

  /// Its left-behind rows as caption lines ([UpdateRows.foldBehind]).
  final bool foldBehind;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final buttons = updateButtons(context, offer);
    final tint = switch (offer.phase) {
      UpdatePhase.done => null,
      UpdatePhase.wentBack => palette.danger,
      _ => palette.signal,
    };
    final mark = switch (offer.phase) {
      UpdatePhase.updating || UpdatePhase.closing => const LiveDot(),
      UpdatePhase.done => ExtensionGlyph(
        icon: 'check',
        name: '',
        color: palette.text,
        size: 12,
      ),
      UpdatePhase.wentBack => Dot(color: palette.danger),
      UpdatePhase.ready => Dot(color: palette.signal),
    };
    final most = MediaQuery.sizeOf(context).height * updateBoxShare;
    return MediaQuery.withClampedTextScaling(
      maxScaleFactor: 2,
      child: Semantics(
        container: true,
        liveRegion: offer.updating,
        child: Container(
          key: const ValueKey('update-foot-box'),
          constraints: BoxConstraints(maxHeight: most < 160 ? 160 : most),
          padding: const EdgeInsets.all(Space.m),
          decoration: BoxDecoration(
            color: tint == null
                ? palette.hover
                : Color.alphaBlend(
                    tint.withValues(alpha: 0.08),
                    palette.sidebar,
                  ),
            borderRadius: BorderRadius.circular(Radii.panel),
            border: Border.all(
              color: tint == null
                  ? palette.hairline
                  : tint.withValues(alpha: 0.24),
            ),
          ),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              // The mark on the title's first line, however it wraps.
              Text.rich(
                TextSpan(
                  children: [
                    WidgetSpan(
                      alignment: PlaceholderAlignment.middle,
                      child: Padding(
                        padding: const EdgeInsets.only(right: Space.s),
                        child: mark,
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
              Flexible(
                child: ScrollsWithFade(
                  fade: 24,
                  child: UpdateRows(offer: offer, foldBehind: foldBehind),
                ),
              ),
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

/// The update along the top of the window: one sentence after its title,
/// saying what Update restarts; then what it leaves behind, in caption;
/// its buttons at the end, or under the words, at their end, where beside
/// them the words would get less than about half the strip.
class _Strip extends StatelessWidget {
  const _Strip({required this.offer});

  final UpdateOfferView offer;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final buttons = updateButtons(context, offer);
    final underWay = offer.underWay;
    final sentence = switch (offer.phase) {
      UpdatePhase.ready => offer.sentence,
      UpdatePhase.updating || UpdatePhase.closing =>
        underWay == null ? '' : '${underWay.name}: ${underWay.says}',
      UpdatePhase.done || UpdatePhase.wentBack => offer.notes.firstOrNull ?? '',
    };
    final lines = [
      if (offer.phase == UpdatePhase.ready)
        for (final row in offer.behind)
          if (row.thing != UpdateThing.app) '${row.name} · ${row.says}',
      if (offer.phase == UpdatePhase.wentBack) ...offer.notes.skip(1),
      ?offer.failure,
    ];
    final words = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text.rich(
          TextSpan(
            children: [
              TextSpan(
                text: offer.title.endsWith('…')
                    ? offer.title
                    : '${offer.title}.',
                style: type.label.copyWith(color: palette.text),
              ),
              if (sentence.isNotEmpty)
                TextSpan(
                  text: ' $sentence',
                  style: type.body.copyWith(color: palette.textMuted),
                ),
            ],
          ),
        ),
        for (final line in lines)
          Text(
            line,
            style: type.caption.copyWith(
              color: line == offer.failure ? palette.danger : palette.textMuted,
            ),
          ),
      ],
    );
    final mark = SizedBox(
      width: Space.l,
      child: Align(
        alignment: Alignment.centerLeft,
        child: switch (offer.phase) {
          UpdatePhase.updating || UpdatePhase.closing => const LiveDot(),
          UpdatePhase.done => ExtensionGlyph(
            icon: 'check',
            name: '',
            color: palette.text,
            size: 12,
          ),
          UpdatePhase.wentBack => Dot(color: palette.danger),
          UpdatePhase.ready => Dot(color: palette.signal),
        },
      ),
    );
    final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
    // The buttons' room beside the words, about: each a word or two.
    final buttonsWide = buttons.length * 110 * (scale < 1 ? 1 : scale);
    // The top of the window, so it drags it like a title bar.
    return WindowDrag(
      child: Container(
        constraints: const BoxConstraints(minHeight: titleBarHeight),
        padding: const EdgeInsets.fromLTRB(Space.xl, Space.s, Space.m, Space.s),
        decoration: BoxDecoration(
          color: palette.sidebar,
          border: Border(bottom: BorderSide(color: palette.hairline)),
        ),
        child: CaptionGap(
          child: LayoutBuilder(
            builder: (context, box) {
              final row = Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  for (final (index, button) in buttons.indexed) ...[
                    if (index > 0) const SizedBox(width: Space.xs),
                    button,
                  ],
                ],
              );
              if (buttons.isNotEmpty &&
                  box.maxWidth - buttonsWide < box.maxWidth / 2) {
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        mark,
                        Expanded(child: words),
                      ],
                    ),
                    const SizedBox(height: Space.s),
                    Align(alignment: Alignment.centerRight, child: row),
                  ],
                );
              }
              return Row(
                children: [
                  mark,
                  Expanded(child: words),
                  if (buttons.isNotEmpty) ...[
                    const SizedBox(width: Space.m),
                    row,
                  ],
                ],
              );
            },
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
