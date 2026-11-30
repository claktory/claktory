// Settings → General's Version row: the version, Check for updates, and
// what the check found (Workspace.update_check), with Update when a newer
// release is ready.

import 'dart:async';

import 'package:flutter/widgets.dart';

import 'app_source.dart' show AppSource, appSource;
import 'claktory_identity.dart' show claktoryName;
import 'computers.dart' show computerStateText;
import 'controls.dart';
import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale, glyphWithText;
import 'org_managed.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'settings_view.dart' show SettingRequests, SettingRow, versionLabel;
import 'update.dart';
import 'usage.dart' show formatAge;

/// What a check found, in the person's words, and whether Update goes with
/// it; null when there's nothing to say (no check yet). Ready, [behind]
/// names the paired devices the update would leave behind; and on a device
/// that can't follow it ([cantFollowUpdate]: [thisDevice], a phone or
/// tablet), it says to update the app first ([appFirst]), and there's no
/// Update: in the Android app, with Download for the app's new version.
({String text, bool ready, bool failed, String? behind, bool appFirst})?
updateCheckAnswer({
  required UpdateCheck check,
  required Workspace workspace,
  required String appVersion,
  required bool replacesApp,
  required String claktory,
  String thisDevice = '',
}) {
  // Newer than what runs here: the backend's, and with [replacesApp] this
  // app's too (after an app-only release the backend still says ready, and
  // for an app already on it, it's up to date).
  final offered = replacesApp
      ? updateOffered(workspace, appVersion)
      : restartsBackend(workspace);
  final latest = workspace.latestRelease.isNotEmpty
      ? workspace.latestRelease
      : check.version;
  String ready() => replacesApp
      ? 'Claktory $latest is ready.'
      : '$claktory can update to Claktory $latest.';
  final cantFollow = cantFollowUpdate(
    workspace,
    thisDevice: thisDevice,
    appVersion: appVersion,
    replacesApp: replacesApp,
  );
  final behind = leftBehindText(leftBehind(workspace, thisDevice));
  return switch (check.state) {
    UpdateCheckState.UPDATE_CHECK_STATE_CHECKING => (
      text: 'Checking for updates…',
      ready: false,
      failed: false,
      behind: null,
      appFirst: false,
    ),
    UpdateCheckState.UPDATE_CHECK_STATE_DOWNLOADING => (
      text: 'Downloading Claktory ${check.version}…',
      ready: false,
      failed: false,
      behind: null,
      appFirst: false,
    ),
    UpdateCheckState.UPDATE_CHECK_STATE_UP_TO_DATE ||
    UpdateCheckState.UPDATE_CHECK_STATE_READY =>
      !offered
          ? (
              text: 'Claktory is up to date.',
              ready: false,
              failed: false,
              behind: null,
              appFirst: false,
            )
          : cantFollow
          ? (
              text: updateAppFirstText(claktory, latest),
              ready: false,
              failed: false,
              behind: null,
              appFirst: true,
            )
          : (
              text: ready(),
              ready: true,
              failed: false,
              behind: behind,
              appFirst: false,
            ),
    UpdateCheckState.UPDATE_CHECK_STATE_FAILED => (
      text: check.error.isEmpty ? "Couldn't check for updates." : check.error,
      ready: false,
      failed: true,
      behind: null,
      appFirst: false,
    ),
    _ => null,
  };
}

/// When the last check ended, as the Version row says it ("Checked 4 min
/// ago"); null while none has, or one is under way.
String? updateCheckedText(UpdateCheck check, DateTime now) =>
    switch (check.state) {
      UpdateCheckState.UPDATE_CHECK_STATE_UP_TO_DATE ||
      UpdateCheckState.UPDATE_CHECK_STATE_READY ||
      UpdateCheckState.UPDATE_CHECK_STATE_FAILED when check.checkedMs > 0 =>
        'Checked ${formatAge(check.checkedMs.toInt(), now)}',
      _ => null,
    };

/// How often Claktory checks for updates, by the computer it runs on: a
/// Mac's sleep holds checks back, so it checks again when it wakes.
String updateCadenceText(Workspace workspace) => workspace.os == 'macos'
    ? 'Claktory checks for updates every 15 minutes and when your Mac wakes.'
    : 'Claktory checks for updates every 15 minutes.';

/// Whether [workspace]'s Claktory gets its updates from here: Check for
/// updates and Update; not one updated where it runs (a container's
/// image) or by its organization.
bool updatesFromHere(Workspace workspace) => switch (workspace.updateSource) {
  UpdateSource.UPDATE_SOURCE_ENVIRONMENT ||
  UpdateSource.UPDATE_SOURCE_ORGANIZATION => false,
  _ => true,
};

/// Where [workspace]'s Claktory ([claktory], "Claktory on Studio", running
/// on [computer], "Studio") gets its updates, and how often it looks, in
/// Settings → Version.
String updateSourceText(
  Workspace workspace,
  String claktory,
  String computer,
) => switch (workspace.updateSource) {
  UpdateSource.UPDATE_SOURCE_THIS_COMPUTER =>
    '$claktory updates only to versions built on $computer.',
  UpdateSource.UPDATE_SOURCE_ENVIRONMENT =>
    '$claktory is updated where it runs, not from here.',
  UpdateSource.UPDATE_SOURCE_ORGANIZATION =>
    'Your organization updates $claktory.',
  _ => updateCadenceText(workspace),
};

/// The last update installed ([Workspace.lastUpdate]), once its new
/// version is running: "Updated to v0.1.32 by Ana's iPhone, 2 h ago", or
/// when an agent asked for it, "Updated to v0.1.32, asked by Rivet and
/// approved on Ana's iPhone, 2 h ago".
String? lastUpdateText(Workspace workspace, DateTime now) {
  if (!workspace.hasLastUpdate()) return null;
  final record = workspace.lastUpdate;
  if (record.doneMs == 0 || record.to.isEmpty) return null;
  final asker = record.askerId.isEmpty
      ? null
      : workspace.agents
                .where((agent) => agent.id == record.askerId)
                .firstOrNull
                ?.name ??
            'an agent';
  final by = asker != null
      ? (record.by.isEmpty
            ? ', asked by $asker'
            : ', asked by $asker and approved on ${record.by}')
      : record.by.isEmpty
      ? ''
      : ' by ${record.by}';
  return 'Updated to ${versionLabel(record.to)}$by, '
      '${formatAge(record.doneMs.toInt(), now)}.';
}

/// The Version row: the version running here, Check for updates, and the
/// answer in place under them, with Update when a release is ready. The
/// same check on every device: the backend's.
class UpdateCheckRow extends StatefulWidget {
  const UpdateCheckRow({super.key, required this.workspace});

  final Workspace workspace;

  @override
  State<UpdateCheckRow> createState() => _UpdateCheckRowState();
}

class _UpdateCheckRowState extends State<UpdateCheckRow> with SettingRequests {
  /// What Update is doing, shared with the strip and the sidebar's box.
  UpdateRun? _run;

  /// "Checked 4 min ago" stays true as the minutes pass.
  Timer? _minutes;

  /// Where this app comes from, once the store says.
  AppSource? _source;

  @override
  void initState() {
    super.initState();
    unawaited(
      appSource().then((source) {
        if (mounted) setState(() => _source = source);
      }),
    );
    _minutes = Timer.periodic(const Duration(minutes: 1), (_) {
      if (mounted) setState(() {});
    });
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final scope = AppScope.scope(context);
    final run = UpdateRun.of(scope.backend);
    if (run == _run) return;
    _run?.removeListener(_changed);
    _run?.hidden();
    _run = run..addListener(_changed);
    run.shown(scope, widget.workspace);
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    _minutes?.cancel();
    _run?.removeListener(_changed);
    _run?.hidden();
    super.dispose();
  }

  bool get _updating => _run?.updating ?? false;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final scope = AppScope.scope(context);
    final workspace = widget.workspace;
    final check = workspace.updateCheck;
    final appVersion = scope.appBuild.version;
    final claktory = claktoryOn(scope.backend);
    final answer = updateCheckAnswer(
      check: check,
      workspace: workspace,
      appVersion: appVersion,
      replacesApp: replacesItself,
      claktory: claktoryName(scope.backend),
      thisDevice: scope.backend.deviceId,
    );
    final busy =
        check.state == UpdateCheckState.UPDATE_CHECK_STATE_CHECKING ||
        check.state == UpdateCheckState.UPDATE_CHECK_STATE_DOWNLOADING;
    final checkButton = Button(
      label: 'Check for updates',
      onPressed: busy || _updating
          ? null
          : () => run(AppScope.of(context).checkForUpdates),
    );
    // The app on its Claktory's own computer comes with its updates: from
    // claktory.com, or built there for a Claktory built from its source.
    final from = _source != null
        ? 'from ${appComesFrom(_source)}'
        : !replacesItself
        ? ''
        : workspace.updateSource == UpdateSource.UPDATE_SOURCE_THIS_COMPUTER
        ? 'built on ${claktoryComputer(scope.backend)}'
        : 'from claktory.com';
    // An organization updates this Claktory (loading its new version
    // where it runs): no Check for updates here.
    final managed = orgManages(workspace, OrgManaged.updates);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'Version',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              VersionRow(
                thing: UpdateThing.claktory,
                name: claktory,
                detail: [
                  if (workspace.version.isNotEmpty)
                    versionLabel(workspace.version),
                  ?updateCheckedText(check, DateTime.now()),
                ].join(' · '),
                trailing: updatesFromHere(workspace) && !managed
                    ? checkButton
                    : null,
              ),
              VersionRow(
                thing: UpdateThing.app,
                name: 'This app',
                detail: [
                  versionLabel(appVersion),
                  if (from.isNotEmpty) from,
                ].join(' · '),
              ),
              for (final computer in workspace.computers)
                VersionRow(
                  thing: UpdateThing.computer,
                  name: computer.name,
                  detail: computerVersionText(computer, workspace.version),
                  trailing:
                      computer.version.isNotEmpty &&
                          computer.updateCommand.isNotEmpty
                      ? Button(
                          label: 'Show the line…',
                          onPressed: () =>
                              AppScope.openSettingsAt(context, 'computers'),
                        )
                      : null,
                ),
              // An app-only release, or Claktory gone back: it's not half
              // an update.
              if (workspace.version.isNotEmpty &&
                  isNewer(appVersion, workspace.version)) ...[
                const SizedBox(height: Space.xs),
                Text(
                  'Some updates change only the app, so this app can be '
                  'newer than $claktory.',
                  style: type.caption.copyWith(color: palette.textMuted),
                ),
              ],
              if (lastUpdateText(workspace, DateTime.now()) case final last?)
                Text(
                  last,
                  style: type.caption.copyWith(color: palette.textMuted),
                ),
              const SizedBox(height: Space.s),
              if (managed)
                OrgManagedNote(
                  workspace: workspace,
                  text: '${orgSubject(workspace)} updates this Claktory.',
                )
              else
                Text(
                  updateSourceText(
                    workspace,
                    claktory,
                    claktoryComputer(scope.backend),
                  ),
                  style: type.caption.copyWith(color: palette.textMuted),
                ),
              // What the check found; an update ready, under way or just
              // done, as the sidebar's box shows it, with its buttons.
              UpdateOffer(
                builder: (context, offer) => Padding(
                  padding: const EdgeInsets.only(top: Space.s),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Text(
                        offer.title,
                        style: type.label.copyWith(
                          color: offer.phase == UpdatePhase.wentBack
                              ? palette.danger
                              : palette.text,
                        ),
                      ),
                      UpdateRows(offer: offer),
                      if (updateButtons(context, offer) case final buttons
                          when buttons.isNotEmpty) ...[
                        const SizedBox(height: Space.s),
                        Wrap(
                          spacing: Space.xs,
                          runSpacing: Space.xs,
                          children: buttons,
                        ),
                      ],
                      // What the browser's download may ask on Android.
                      if (offer.appFirst != null && !updatesHere) ...[
                        const SizedBox(height: Space.xs),
                        Text(
                          'Android may ask you to let your browser install '
                          'apps.',
                          style: type.caption.copyWith(
                            color: palette.textMuted,
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
              ),
              if (answer != null &&
                  !answer.ready &&
                  !answer.appFirst &&
                  !_updating) ...[
                const SizedBox(height: Space.s),
                Text(
                  answer.text,
                  style: type.caption.copyWith(
                    color: answer.failed ? palette.danger : palette.textMuted,
                  ),
                ),
              ],
              // On Android, a new version of this app.
              const AndroidUpdateNotice(padding: EdgeInsets.only(top: Space.s)),
            ],
          ),
        ),
        failureLine(palette),
      ],
    );
  }
}

/// A computer agents work on, in Settings → Version: the version its worker
/// runs and how it gets [claktory]'s, once it has said; until then how it
/// is.
String computerVersionText(Computer computer, String claktory) {
  final version = computer.version;
  if (version.isEmpty) return computerStateText(computer);
  final how = computer.updatingTo.isNotEmpty
      ? 'updating to ${versionLabel(computer.updatingTo)}'
      : !isNewer(claktory, version)
      ? computer.updatesItself
            ? 'updates by itself'
            : ''
      : computer.updatesItself && computer.updateCommand.isEmpty
      ? "updates by itself when it's next online"
      : 'needs one line run there to update. Its agents keep working '
            'meanwhile.';
  return [versionLabel(version), if (how.isNotEmpty) how].join(' · ');
}

/// One thing's version in Settings → Version: its glyph, its name, its
/// version and where it comes from under the name, and a button at its
/// end.
class VersionRow extends StatelessWidget {
  const VersionRow({
    super.key,
    required this.thing,
    required this.name,
    required this.detail,
    this.trailing,
  });

  final UpdateThing thing;
  final String name;
  final String detail;
  final Widget? trailing;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final words = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(name, style: type.body.copyWith(color: palette.text)),
        if (detail.isNotEmpty)
          Text(
            detail,
            style: type.caption.copyWith(
              color: palette.textMuted,
              fontFeatures: const [FontFeature.tabularFigures()],
            ),
          ),
      ],
    );
    final trailing = this.trailing;
    final named = Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Padding(
          padding: const EdgeInsets.only(top: 2),
          child: glyphWithText(context, updateThingGlyph(thing, palette)),
        ),
        const SizedBox(width: Space.s),
        Expanded(child: words),
      ],
    );
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: Space.xs),
      child: trailing == null
          ? named
          : LayoutBuilder(
              // The button at the row's end, or under the words where the
              // two don't fit side by side.
              builder: (context, constraints) =>
                  constraints.maxWidth <
                      MediaQuery.textScalerOf(context).scale(360)
                  ? Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        named,
                        const SizedBox(height: Space.s),
                        trailing,
                      ],
                    )
                  : Row(
                      children: [
                        Expanded(child: named),
                        const SizedBox(width: Space.m),
                        trailing,
                      ],
                    ),
            ),
    );
  }
}
