import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import 'android/android_app_updates.dart';
import 'app_source.dart';
import 'claktory_identity.dart';
import 'controls.dart';
import 'identity.dart';
import 'mobile/platform_policy.dart';
import 'command_card.dart' show CommandBlock;
import 'mobile/metrics.dart' show TypeScale;
import 'name_step.dart' show StepButtons, StepCard, stepTitleStyle;
import 'protocol/factory/v1/factory.pb.dart' show Workspace;
import 'usage_wait.dart' show atWork;
import 'scope.dart';
import 'update.dart';

/// Which side is too old when this app and its Claktory's backend can't
/// work together.
enum Mismatch {
  /// The backend is on an older line than this app: update Claktory.
  backendOlder,

  /// This app is on an older line than the backend: update the app.
  appOlder,
}

/// A numbered version's line, its first two numbers: v0.1.11 and
/// v0.1.12-dev.x are both on 0.1. A release stamped `--incompatible` starts
/// a new line (v0.1.7 → v0.2.0), and only versions on one line work
/// together. Null for what isn't numbered ("dev", the date stamps from
/// before v0.1.0).
(BigInt, BigInt)? versionLine(String version) {
  final numbered = RegExp(r'^v(\d+)\.(\d+)\.\d+(?:-.*)?$').firstMatch(version);
  if (numbered == null) return null;
  return (BigInt.parse(numbered.group(1)!), BigInt.parse(numbered.group(2)!));
}

/// Whether an app at [appVersion] and a backend at [backendVersion]
/// (Workspace.version) can't work together, and which is too old. Null
/// when they can, or when either isn't numbered: a dev build, or a backend
/// from before v0.1.0, which no release has called incompatible.
Mismatch? mismatch(String appVersion, String backendVersion) {
  final app = versionLine(appVersion);
  final backend = versionLine(backendVersion);
  if (app == null || backend == null || app == backend) return null;
  final older =
      backend.$1 < app.$1 || (backend.$1 == app.$1 && backend.$2 < app.$2);
  return older ? Mismatch.backendOlder : Mismatch.appOlder;
}

/// The mismatch between this app and the Claktory it shows, once its
/// workspace has come.
Mismatch? mismatchIn(BuildContext context) {
  final scope = AppScope.scope(context);
  final store = scope.backend.workspace;
  if (!store.received) return null;
  return mismatch(scope.appBuild.version, store.workspace.version);
}

/// Over the whole window while this app and its Claktory can't work
/// together: which to update, and how. The Update banner stays clickable
/// above it where it can do it.
class VersionStep extends StatelessWidget {
  const VersionStep({super.key, required this.which, this.openAndroidPage});

  final Mismatch which;

  /// The browser action can be replaced when embedding or testing this step.
  /// The adapter still restricts it to the stable public install page.
  final Future<bool> Function(Uri)? openAndroidPage;

  /// Whether the step has its own button to update with (an iPhone, an
  /// iPad, the Android app), so no banner need offer it over the step.
  static bool get updatesItself =>
      defaultTargetPlatform == TargetPlatform.iOS ||
      (defaultTargetPlatform == TargetPlatform.android &&
          PhonePlatformPolicy.current.touch);

  @override
  Widget build(BuildContext context) {
    // An iPhone, an iPad and the Android app: the step names which side to
    // update and has the button for it.
    if (updatesItself) {
      return _TouchVersionStep(which: which, openAndroidPage: openAndroidPage);
    }
    final palette = Palette.of(context);
    final scope = AppScope.scope(context);
    final workspace = scope.backend.workspace.workspace;
    final appVersion = scope.appBuild.version;
    final machine = claktoryName(scope.backend);
    final phone = defaultTargetPlatform == TargetPlatform.iOS;
    final android =
        defaultTargetPlatform == TargetPlatform.android &&
        PhonePlatformPolicy.current.touch;
    // The banner shows where the latest release fixes it: it updates the
    // backend, and on a Mac this app too.
    final latest = versionLine(workspace.latestRelease);
    // No banner on a phone: there the backend's own device updates it; nor
    // in the Android app, which never updates Claktory ([updatesHere]).
    final banner = !isPhoneLayout(context) && updatesHere;
    final fixes = switch (which) {
      Mismatch.backendOlder =>
        banner &&
            latest != null &&
            mismatch(appVersion, workspace.latestRelease) == null &&
            restartsBackend(workspace),
      // Only where Update replaces this app ([replacesItself]): an
      // iPhone's or iPad's comes from its store.
      Mismatch.appOlder =>
        banner &&
            replacesItself &&
            latest != null &&
            latest == versionLine(workspace.version) &&
            isNewer(workspace.latestRelease, appVersion),
    };
    final press = phone ? 'Tap' : 'Click';
    final (title, what, how) = switch (which) {
      Mismatch.backendOlder => (
        'Update Claktory to use this app',
        'This app is $appVersion, but Claktory on $machine is still '
            '${workspace.version}.',
        fixes
            ? '$press Update above to update it.'
            : 'Update Claktory on $machine, then come back.',
      ),
      Mismatch.appOlder => (
        'This app is too old for this Claktory',
        'This app is $appVersion, but Claktory on $machine is already '
            '${workspace.version}.',
        fixes
            ? '$press Update above to update the app.'
            : phone
            ? 'Update Claktory from the App Store or TestFlight, then open '
                  'it again.'
            : 'Update this app, then open it again.',
      ),
    };
    return StepCard(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(title, style: TextStyles.emphasis.copyWith(color: palette.text)),
          const SizedBox(height: Space.s),
          Text(what, style: TextStyles.body.copyWith(color: palette.textMuted)),
          const SizedBox(height: Space.s),
          Text(how, style: TextStyles.body.copyWith(color: palette.text)),
          if (android && which == Mismatch.appOlder) ...[
            const SizedBox(height: Space.l),
            _AndroidAppDownloadLink(open: openAndroidPage),
          ],
        ],
      ),
    );
  }
}

/// What the person runs on the computer Claktory is on to update it, when
/// this app can't: the online installer, which installs the newest release
/// over what's there.
const updateClaktoryCommand =
    'curl -fsSL https://claktory.com/install.sh | bash';

/// [VersionStep] on a touch screen (an iPhone, an iPad, the Android app).
/// Too old, this app: its store, or Android's Download. Too new for
/// Claktory: Update Claktory on Studio right in the step where Studio has
/// a release this app works with (it updates only Claktory, as a phone's
/// Update does); else the line to run there. Either way it goes by itself
/// once the two match.
class _TouchVersionStep extends StatefulWidget {
  const _TouchVersionStep({required this.which, this.openAndroidPage});

  final Mismatch which;
  final Future<bool> Function(Uri)? openAndroidPage;

  @override
  State<_TouchVersionStep> createState() => _TouchVersionStepState();
}

class _TouchVersionStepState extends State<_TouchVersionStep> {
  AppSource? _source;
  var _updating = false;
  String? _failure;

  @override
  void initState() {
    super.initState();
    appSource().then((source) {
      if (mounted && source != _source) setState(() => _source = source);
    });
  }

  Future<void> _update(AppScope scope, Workspace workspace) async {
    setState(() {
      _updating = true;
      _failure = null;
    });
    try {
      await installLatest(scope, workspace, app: false);
    } on Exception catch (failure) {
      if (mounted) setState(() => _failure = updateFailureLine(failure));
    } finally {
      if (mounted) setState(() => _updating = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final scope = AppScope.scope(context);
    final workspace = scope.backend.workspace.workspace;
    final appVersion = scope.appBuild.version;
    final claktory = claktoryOn(scope.backend);
    final machine = claktoryComputer(scope.backend);
    final android = defaultTargetPlatform == TargetPlatform.android;
    final restarting = updateRestartText(scope.backend);
    // Studio has a release this app works with, and installing it
    // restarts Claktory there: Update does it from here.
    final updates =
        widget.which == Mismatch.backendOlder &&
        versionLine(workspace.latestRelease) != null &&
        mismatch(appVersion, workspace.latestRelease) == null &&
        restartsBackend(workspace);
    Widget words(String text, {Color? color}) => Text(
      text,
      style: type.body.copyWith(color: color ?? palette.textMuted),
    );
    final List<Widget> body;
    final List<Widget> buttons;
    switch (widget.which) {
      case Mismatch.appOlder:
        final from = android ? 'claktory.com/android' : appComesFrom(_source);
        body = [
          words(
            '$claktory is ${workspace.version}, and this app ($appVersion) '
            "can't work with it. Get the new app from $from.",
          ),
        ];
        buttons = [
          if (android)
            _AndroidAppDownloadLink(open: widget.openAndroidPage)
          else
            const AppSourceButton(primary: true),
        ];
      case Mismatch.backendOlder when updates:
        final working = [
          for (final agent in workspace.agents)
            if (atWork(agent)) agent.name,
        ];
        body = [
          words(
            'This app is $appVersion, and $claktory is still '
            '${workspace.version}.',
          ),
          UpdateRowView(
            row: UpdateRow(
              UpdateThing.claktory,
              claktory,
              restarting ?? claktoryRestartsText(working),
              state: _updating || restarting != null
                  ? UpdateRowState.underWay
                  : UpdateRowState.ready,
            ),
          ),
          if (_failure case final failure?)
            Semantics(
              liveRegion: true,
              child: Text(
                failure,
                style: type.caption.copyWith(color: palette.danger),
              ),
            ),
        ];
        final busy = _updating || restarting != null;
        buttons = [
          Button(
            label: busy ? 'Updating…' : 'Update $claktory',
            primary: true,
            onPressed: busy ? null : () => unawaited(_update(scope, workspace)),
          ),
        ];
      case Mismatch.backendOlder:
        body = [
          words(
            'This app is $appVersion, and $claktory is still '
            '${workspace.version}. On $machine, run this line to update it:',
          ),
          const CommandBlock(updateClaktoryCommand, label: 'Copy command'),
          Text(
            'This closes by itself once $claktory is updated.',
            style: type.caption.copyWith(color: palette.textFaint),
          ),
        ];
        buttons = const [];
    }
    final title = switch (widget.which) {
      Mismatch.appOlder => 'Update this app',
      Mismatch.backendOlder => 'Update $claktory',
    };
    return StepCard(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Semantics(
            header: true,
            child: Text(
              title,
              style: stepTitleStyle(context).copyWith(color: palette.text),
            ),
          ),
          for (final part in body) ...[const SizedBox(height: Space.s), part],
          if (buttons.isNotEmpty) ...[
            const SizedBox(height: Space.l),
            StepButtons(children: buttons),
          ],
        ],
      ),
    );
  }
}

/// No backend connection or latest-version fetch is needed to recover from
/// an app lockout: the public page always points at the current Android APK.
class _AndroidAppDownloadLink extends StatefulWidget {
  const _AndroidAppDownloadLink({this.open});

  final Future<bool> Function(Uri)? open;

  @override
  State<_AndroidAppDownloadLink> createState() =>
      _AndroidAppDownloadLinkState();
}

class _AndroidAppDownloadLinkState extends State<_AndroidAppDownloadLink> {
  var _opening = false;
  var _failed = false;

  Future<void> _open() async {
    if (_opening) return;
    setState(() {
      _opening = true;
      _failed = false;
    });
    final opened = await openAndroidAppUpdatePage(open: widget.open);
    if (!mounted) return;
    setState(() {
      _opening = false;
      _failed = !opened;
    });
  }

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Button(
        label: _opening ? 'Opening…' : 'Download',
        primary: true,
        onPressed: _opening ? null : _open,
      ),
      if (_failed) ...[
        const SizedBox(height: Space.s),
        Semantics(
          liveRegion: true,
          child: Text(
            "Couldn't open the download page. Try again.",
            style: TextStyles.body.copyWith(
              color: Palette.of(context).textMuted,
            ),
          ),
        ),
      ],
    ],
  );
}
