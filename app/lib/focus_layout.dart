import 'protocol/factory/v1/factory.pb.dart';

/// Focus mode's layout on [device] (Backend.focusDeviceId): its entry in
/// Settings.focus_layouts, or, for a device that never changed one, the
/// list shown and the agent's conversation beside requests but not beside
/// reviews, where the file needs the room.
FocusLayout focusLayoutOf(Workspace workspace, String device) {
  for (final layout in workspace.settings.focusLayouts) {
    if (layout.device == device) return layout;
  }
  return FocusLayout(
    device: device,
    showList: true,
    showConversation: true,
    showReviewConversation: false,
  );
}
