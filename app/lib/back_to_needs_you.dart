// "Back to Needs you": the band over a conversation focus mode was left
// for on purpose (Go to conversation), its sitting kept. It, Esc while
// nothing else takes it, and ⌘⇧N bring focus mode back on the same
// request.
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'controls.dart';
import 'focus_mode.dart';
import 'identity.dart';
import 'panes.dart' show BandChip;
import 'scope.dart';

/// The band over the conversation of [agentId], [chatId] or [pipeId]
/// (one of them), while focus mode was left for it and its sitting is
/// kept ([focusAwayOf]); nothing otherwise.
class BackToNeedsYou extends StatefulWidget {
  const BackToNeedsYou({
    super.key,
    this.agentId = '',
    this.chatId = '',
    this.pipeId = '',
  });

  final String agentId;
  final String chatId;
  final String pipeId;

  @override
  State<BackToNeedsYou> createState() => _BackToNeedsYouState();
}

class _BackToNeedsYouState extends State<BackToNeedsYou> {
  @override
  void initState() {
    super.initState();
    FocusManager.instance.addLateKeyEventHandler(_escape);
  }

  @override
  void dispose() {
    FocusManager.instance.removeLateKeyEventHandler(_escape);
    super.dispose();
  }

  /// Whether the band shows here: focus mode was left for this
  /// conversation, or for one with none of its own.
  bool _here(FocusAway? away) {
    if (away == null) return false;
    final anywhere =
        away.agentId.isEmpty && away.chatId.isEmpty && away.pipeId.isEmpty;
    bool same(String a, String b) => a.isNotEmpty && a == b;
    return anywhere ||
        same(away.agentId, widget.agentId) ||
        same(away.chatId, widget.chatId) ||
        same(away.pipeId, widget.pipeId);
  }

  void _back() => setFocusMode(AppScope.of(context), true);

  /// Esc that nothing in the window took (a field, a menu, a dialog).
  KeyEventResult _escape(KeyEvent event) {
    if (event is! KeyDownEvent ||
        event.logicalKey != LogicalKeyboardKey.escape ||
        !mounted ||
        modalOpen ||
        !_here(focusAwayOf(AppScope.of(context)))) {
      return KeyEventResult.ignored;
    }
    _back();
    return KeyEventResult.handled;
  }

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    return ListenableBuilder(
      // The workspace too, so it goes once the hour is over.
      listenable: Listenable.merge([
        focusAwayChanges(backend),
        backend.workspace,
      ]),
      builder: (context, _) {
        if (!_here(focusAwayOf(backend))) return const SizedBox.shrink();
        final palette = Palette.of(context);
        return Container(
          padding: const EdgeInsets.symmetric(
            horizontal: Space.m,
            vertical: Space.xs,
          ),
          decoration: BoxDecoration(
            color: palette.sidebar,
            border: Border(bottom: BorderSide(color: palette.hairline)),
          ),
          alignment: AlignmentDirectional.centerStart,
          child: BandChip(
            label: 'Back to Needs you',
            onTap: _back,
            leading: (color) => Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                ExtensionGlyph(
                  icon: 'arrow-left',
                  name: 'Back',
                  color: color,
                  size: 14,
                ),
                const SizedBox(width: Space.xs + 2),
                const Dot(color: signal, size: 7),
              ],
            ),
          ),
        );
      },
    );
  }
}
