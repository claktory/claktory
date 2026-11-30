import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'claktory_identity.dart' show claktoryName;
import 'errands/browser_settings.dart' show CopyableCommand;
import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale;
import 'mobile/presentation.dart' show SheetAction, showActions;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'settings_view.dart' show SettingRequests, SettingRow, SettingSwitch;

/// Settings → Security's section id, where Claktory's security alerts open.
const securitySection = 'security';

/// Whether this Claktory offers containing agents' commands at all: on a
/// Mac or Linux, never Windows.
bool containmentOffered(Workspace workspace) =>
    workspace.os == 'macos' || workspace.os == 'linux';

/// The switch's note: what it keeps from agents, and what they then ask the
/// person to run.
String containmentNote(Workspace workspace) =>
    "Keeps what agents run away from Claktory's keys, your clipboard and "
    'anything that runs later as you. Agents then ask you to run '
    '${workspace.os == 'linux' ? '' : 'Homebrew installs, '}Docker and your '
    'own servers.';

/// Whether the person is sure: turning containment off lets agents'
/// commands run uncontained.
Future<bool> confirmContainmentOff(BuildContext context) async {
  final sure = await showActions<bool>(
    context,
    title: 'Turn off containment?',
    message: "Agents' commands run uncontained until you turn it on again.",
    actions: const [SheetAction('Turn off', true, destructive: true)],
  );
  return sure == true;
}

/// Turns containment off once the person is sure; completes with whether
/// it was.
Future<bool> turnOffContainment(BuildContext context, Backend backend) async {
  if (!await confirmContainmentOff(context)) return false;
  await backend.setCommandContainment(false);
  return true;
}

/// Where the setup command runs, as a step says it: "this computer" on it,
/// else the Claktory's name, since it has to run there.
String containmentComputer(Backend backend) =>
    backend.localBackend && backend.target == null
    ? 'this computer'
    : claktoryName(backend);

/// Settings → Security: "Contain agents' commands", turned off only after
/// asking. Where this computer can't contain them, the switch is disabled
/// and the section says why and, when a command fixes it, the steps.
class SecuritySettings extends StatefulWidget {
  const SecuritySettings({super.key, required this.workspace});

  final Workspace workspace;

  @override
  State<SecuritySettings> createState() => _SecuritySettingsState();
}

class _SecuritySettingsState extends State<SecuritySettings>
    with SettingRequests {
  /// What changed by itself while it's shown: it turned on after a fix
  /// ("On now."), or can be turned on ("Available now."). Gone once the
  /// person leaves Settings.
  String _now = '';

  @override
  void didUpdateWidget(SecuritySettings old) {
    super.didUpdateWidget(old);
    final was = old.workspace.settings;
    final settings = widget.workspace.settings;
    if (settings.commandContainment && !was.commandContainment) {
      _now = settings.commandContainmentChosen ? '' : 'On now.';
    } else if (settings.commandContainmentAvailable &&
        !was.commandContainmentAvailable &&
        !settings.commandContainment) {
      _now = 'Available now.';
    } else if (!settings.commandContainmentAvailable) {
      _now = '';
    }
  }

  Future<void> _set(bool on) async {
    final backend = AppScope.of(context);
    if (on) return run(() => backend.setCommandContainment(true));
    if (!await confirmContainmentOff(context)) return;
    await run(() => backend.setCommandContainment(false));
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final settings = widget.workspace.settings;
    final available = settings.commandContainmentAvailable;
    final setup = settings.commandContainmentSetup.trim();
    final reason = settings.commandContainmentUnavailable.trim();
    final where = containmentComputer(AppScope.of(context));
    Text line(String text, {Color? color, Key? key}) => Text(
      text,
      key: key,
      style: type.caption.copyWith(color: color ?? palette.textMuted),
    );
    const indent = EdgeInsets.only(left: 28 + Space.m);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'Commands',
          top: true,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              SettingSwitch(
                label: "Contain agents' commands",
                note: containmentNote(widget.workspace),
                value: available && settings.commandContainment,
                onChanged: available ? _set : null,
              ),
              if (_now.isNotEmpty) ...[
                const SizedBox(height: Space.xs),
                Padding(
                  padding: indent,
                  child: line(
                    _now,
                    color: palette.text,
                    key: const ValueKey('containment-now'),
                  ),
                ),
              ],
              if (!available) ...[
                const SizedBox(height: Space.s),
                Container(height: 1, color: palette.hairline),
                const SizedBox(height: Space.s),
                Padding(
                  padding: indent,
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    spacing: Space.xs,
                    children: [
                      line(
                        setup.isEmpty
                            ? 'Not available on this computer.'
                            : 'Not available on this computer yet.',
                        color: palette.text,
                      ),
                      if (reason.isNotEmpty) line(reason),
                      if (setup.isNotEmpty) ...[
                        const SizedBox(height: Space.xs),
                        line(
                          '1. Run this in a terminal on $where. It asks for '
                          'your password'
                          '${settings.commandContainmentSetupRestarts ? ', then restarts the computer' : ''}.',
                        ),
                        CopyableCommand(setup),
                        line(
                          !settings.commandContainmentSetupRestarts
                              ? '2. Within a minute, you can turn it on here.'
                              : settings.commandContainmentChosen
                              ? '2. After the restart, turn it on here. '
                                    'Claktory and your agents start again by '
                                    'themselves.'
                              : '2. After the restart, Claktory starts again '
                                    'with your agents, and containment turns '
                                    'on.',
                        ),
                      ],
                    ],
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
