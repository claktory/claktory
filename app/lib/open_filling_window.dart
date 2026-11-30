import 'package:flutter/widgets.dart';

import 'controls.dart';
import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale;
import 'panes.dart' show appKind, browserKind;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'settings_view.dart' show SettingRequests, SettingRow;

/// A kind of window the person chooses how it opens: beside the
/// conversation, as a pane, or filling the window. [kind] is its panes'
/// kind, as the backend's setting names it.
typedef WindowKind = ({String kind, String label, bool fillsByDefault});

/// Every kind, in Settings' order. Apps fill the window by default, as
/// they do from the dock; everything else opens beside the conversation.
const windowKinds = <WindowKind>[
  (kind: 'text', label: 'Text files', fillsByDefault: false),
  (kind: 'image', label: 'Pictures', fillsByDefault: false),
  (kind: 'video', label: 'Videos', fillsByDefault: false),
  (kind: 'audio', label: 'Sound files', fillsByDefault: false),
  (kind: 'pdf', label: 'PDFs', fillsByDefault: false),
  (kind: appKind, label: 'Apps', fillsByDefault: true),
  (kind: 'files', label: 'Project files', fillsByDefault: false),
  (kind: browserKind, label: "Agents' browsers", fillsByDefault: false),
  (kind: 'settings', label: 'Settings', fillsByDefault: false),
  (kind: 'marketplace', label: 'Marketplace', fillsByDefault: false),
  (kind: 'changelog', label: "What's new", fillsByDefault: false),
  (kind: 'map', label: 'Map', fillsByDefault: false),
  (kind: 'usage', label: 'Usage', fillsByDefault: false),
  (kind: 'inbox', label: 'Needs you', fillsByDefault: false),
  (kind: 'monitors', label: 'Monitors', fillsByDefault: false),
];

/// The setting's key for one app's views, over the one for every app.
String appWindowKind(String appId) => '$appKind:$appId';

/// Whether a window of [kind] (for an app's view, [appId]'s) opens
/// filling the window, as [settings] say or by default.
bool opensFillingWindow(Settings settings, String kind, {String appId = ''}) {
  final chosen = settings.openFillingWindow;
  if (kind == appKind && appId.isNotEmpty) {
    if (chosen[appWindowKind(appId)] case final fills?) return fills;
  }
  if (chosen[kind] case final fills?) return fills;
  for (final known in windowKinds) {
    if (known.kind == kind) return known.fillsByDefault;
  }
  return false;
}

/// Whether [leaf], a pane just opened, opens filling the window.
bool leafFillsWindow(Settings settings, ViewLeaf leaf) =>
    opensFillingWindow(settings, leaf.kind, appId: leaf.appId);

/// Settings → Display's choice of how each kind of window opens, for
/// everyone opening it: the person, or an agent showing it.
class OpenFillingWindowSettings extends StatefulWidget {
  const OpenFillingWindowSettings({super.key, required this.workspace});

  final Workspace workspace;

  @override
  State<OpenFillingWindowSettings> createState() =>
      _OpenFillingWindowSettingsState();
}

class _OpenFillingWindowSettingsState extends State<OpenFillingWindowSettings>
    with SettingRequests {
  Future<void> _set(Map<String, bool> kinds) => run(
    () => AppScope.of(context).updateSettings(
      UpdateSettings(
        openFillingWindow: OpenFillingWindow(kinds: kinds.entries),
      ),
    ),
  );

  /// [kind] set to [fills], or back to its default with null.
  void _choose(String kind, bool? fills) {
    final kinds = {...widget.workspace.settings.openFillingWindow};
    if (fills == null) {
      kinds.remove(kind);
    } else {
      kinds[kind] = fills;
    }
    _set(kinds);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final settings = widget.workspace.settings;
    final chosen = settings.openFillingWindow;
    final apps = [
      for (final app in widget.workspace.apps)
        if (app.views.isNotEmpty) app,
    ];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'How windows open',
          top: true,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(
                'Choose where each kind opens, whether you open it or an '
                'agent shows it. On a phone, everything fills the screen.',
                style: TypeScale.of(context).caption
                    .copyWith(color: palette.textMuted),
              ),
              for (final known in windowKinds) ...[
                const SizedBox(height: Space.s),
                _KindRow(
                  key: ValueKey('open-filling-${known.kind}'),
                  label: known.label,
                  fills: opensFillingWindow(settings, known.kind),
                  fillsByDefault: known.fillsByDefault,
                  onChanged: (fills) => _choose(
                    known.kind,
                    fills == known.fillsByDefault ? null : fills,
                  ),
                ),
                if (known.kind == appKind)
                  for (final app in apps) ...[
                    const SizedBox(height: Space.s),
                    _KindRow(
                      key: ValueKey('open-filling-app:${app.id}'),
                      label: app.name,
                      indent: true,
                      fills: opensFillingWindow(
                        settings,
                        appKind,
                        appId: app.id,
                      ),
                      fillsByDefault: opensFillingWindow(settings, appKind),
                      defaultLabel: 'like other apps',
                      onChanged: (fills) => _choose(
                        appWindowKind(app.id),
                        fills == opensFillingWindow(settings, appKind)
                            ? null
                            : fills,
                      ),
                    ),
                  ],
              ],
              if (chosen.isNotEmpty) ...[
                const SizedBox(height: Space.m),
                Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: Button(
                    label: 'Restore defaults',
                    onPressed: () => _set(const {}),
                  ),
                ),
              ],
            ],
          ),
        ),
        failureLine(palette),
      ],
    );
  }
}

/// One kind's row: its name, then beside the conversation or filling the
/// window, the one it has by default saying so. Side by side where there's
/// room, else the choice under the name.
class _KindRow extends StatelessWidget {
  const _KindRow({
    super.key,
    required this.label,
    required this.fills,
    required this.fillsByDefault,
    required this.onChanged,
    this.defaultLabel = 'default',
    this.indent = false,
  });

  final String label;
  final bool fills;
  final bool fillsByDefault;
  final ValueChanged<bool> onChanged;

  /// What the default is called: "like other apps" for one app's row.
  final String defaultLabel;

  /// Under the row it follows by default (an app's, under Apps).
  final bool indent;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    String named(bool option, String words) =>
        option == fillsByDefault ? '$words ($defaultLabel)' : words;
    final name = Text(
      label,
      style: TypeScale.of(context).body.copyWith(color: palette.text),
    );
    final choice = Select<bool>(
      value: fills,
      options: [
        SelectOption(false, named(false, 'Beside the conversation')),
        SelectOption(true, named(true, 'Fill the window')),
      ],
      onChanged: onChanged,
    );
    return Padding(
      padding: EdgeInsetsDirectional.only(start: indent ? Space.l : 0),
      child: LayoutBuilder(
        builder: (context, constraints) {
          final wide =
              constraints.maxWidth >=
              440 * MediaQuery.textScalerOf(context).scale(1);
          if (!wide) {
            return Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                name,
                const SizedBox(height: Space.xs),
                choice,
              ],
            );
          }
          return Row(
            children: [
              Expanded(child: name),
              const SizedBox(width: Space.m),
              SizedBox(width: 260, child: choice),
            ],
          );
        },
      ),
    );
  }
}
