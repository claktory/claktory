import 'package:flutter/widgets.dart';

import 'focus_layout.dart';
import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale;
import 'notification_settings.dart' show NotificationSwitch;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'settings_view.dart' show SettingRequests, SettingRow;

/// Settings → Display → Focus mode: what focus mode shows beside a request
/// on this device, the same settings its List and Conversation toggles
/// change.
class FocusLayoutSettings extends StatefulWidget {
  const FocusLayoutSettings({super.key, required this.workspace});

  final Workspace workspace;

  @override
  State<FocusLayoutSettings> createState() => _FocusLayoutSettingsState();
}

class _FocusLayoutSettingsState extends State<FocusLayoutSettings>
    with SettingRequests {
  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final layout = focusLayoutOf(widget.workspace, backend.focusDeviceId);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingRow(
          label: 'Focus mode',
          top: true,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              NotificationSwitch(
                label: 'Show the list',
                value: layout.showList,
                onChanged: (on) =>
                    run(() => backend.setFocusLayout(showList: on)),
              ),
              const SizedBox(height: Space.s),
              NotificationSwitch(
                label: 'Show the conversation beside reviews',
                value: layout.showReviewConversation,
                onChanged: (on) => run(
                  () => backend.setFocusLayout(showReviewConversation: on),
                ),
              ),
              const SizedBox(height: Space.s),
              NotificationSwitch(
                label: 'Show the conversation beside other requests',
                value: layout.showConversation,
                onChanged: (on) =>
                    run(() => backend.setFocusLayout(showConversation: on)),
              ),
              const SizedBox(height: Space.s),
              Text(
                'Each of your devices keeps its own.',
                style: TypeScale.of(context).caption
                    .copyWith(color: palette.textMuted),
              ),
            ],
          ),
        ),
        failureLine(palette),
      ],
    );
  }
}
