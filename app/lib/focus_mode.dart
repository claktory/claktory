// Focus mode on this device, and the sitting it keeps: on and off, and
// the layer that holds the window under it.
import 'package:clock/clock.dart';
import 'package:flutter/foundation.dart'
    show ValueListenable, TargetPlatform, defaultTargetPlatform;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'identity.dart' show isPhoneLayout;
import 'inbox.dart' show NeedsYouItem, openNeedsYouItem;
import 'ipad/workbench.dart' show WorkbenchScope;
import 'needs_you_focus.dart'
    show FocusSession, NeedsYouFocus, focusModeKey, openOverStage;
import 'needs_you_history.dart' show openHistoryRecord;
import 'protocol/factory/v1/factory.pb.dart' show NeedsYouRecord;
import 'scope.dart';

/// Whether this device is in focus mode on a Claktory: the backend's
/// (Settings.focus_mode, §9.1), each device its own. A change shows at
/// once, before the backend says so; a Claktory too old to keep it keeps
/// it for this run. Every run starts out of it: the
/// first time this run hears from the Claktory, a device it still lists
/// (quit in focus mode, or put there from another Claktory's queue) is
/// taken out, so the app never opens into it.
class _FocusMode extends ChangeNotifier implements ValueListenable<bool> {
  _FocusMode(this._backend) {
    _backend.workspace.addListener(_changed);
    _kept = _keptOn;
    _startOut();
  }

  final Backend _backend;
  late bool _kept;

  /// Whether this run has heard from the Claktory yet.
  var _started = false;

  /// Out of focus mode at the start of the run, once the Claktory's
  /// settings are known: never shown on, the backend told.
  void _startOut() {
    if (_started || !_backend.workspace.received) return;
    _started = true;
    if (_kept && _asked == null) set(false);
  }

  /// Set here and not yet said back.
  bool? _asked;

  bool get _keptOn => _backend.workspace.workspace.settings.focusMode.contains(
    _backend.focusDeviceId,
  );

  @override
  bool get value => _asked ?? _kept;

  void _changed() {
    if (!_started) {
      _kept = _keptOn;
      _startOut();
      if (!_started) return;
    }
    final was = value;
    final kept = _keptOn;
    if (kept != _kept) {
      _kept = kept;
      // Said back, or changed since (on another device's say).
      _asked = null;
    } else if (_asked == kept) {
      _asked = null;
    }
    if (value != was) notifyListeners();
  }

  void set(bool on) {
    if (on == value) return;
    if (on && away.value != null) {
      // Back within the hour, to the request it was left on; later, a new
      // sitting from the top.
      if (!_awayStillKept) _endSitting();
      _letAwayGo();
    }
    _asked = on;
    notifyListeners();
    _backend.setFocusMode(on).catchError((Object error) {
      // An older Claktory: this run keeps it.
      if (error is! RequestFailure) throw error;
    });
  }

  /// The sitting while focus mode is on, kept here rather than by the
  /// layer showing it: an iPad's window crossing into the phone's layout
  /// and back builds a new window, and a new layer, and the sitting and
  /// its card go on in it.
  FocusSession? _session;

  /// The layers showing [_session].
  var _holders = 0;

  /// [_session] for a layer that shows it, made when there's none.
  FocusSession _hold() {
    _holders++;
    return _session ??= FocusSession(_backend);
  }

  /// A layer stopped showing [_session]: once none does after this frame
  /// (focus mode left, another Claktory shown, the window gone), the
  /// sitting ends, unless it was left for a conversation ([away]); a
  /// layer built in its place in the same frame keeps it.
  void _release() {
    _holders--;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (_holders > 0 || away.value != null) return;
      _endSitting();
    });
  }

  void _endSitting() {
    final session = _session;
    _session = null;
    session?.dispose();
  }

  /// Where focus mode was left for on purpose, its sitting kept
  /// ([leaveFocusModeForConversation]), and since when; null otherwise.
  final away = ValueNotifier<FocusAway?>(null);

  void _keepAway(FocusAway left) => away.value = left;

  void _letAwayGo() => away.value = null;

  bool get _awayStillKept {
    final left = away.value;
    return left != null &&
        clock.now().difference(left.since) < focusSittingKeptFor;
  }
}

/// A conversation focus mode was left for on purpose, its sitting kept:
/// its agent's, chat's or pipe's id (all empty for one with none of its
/// own, such as the first agent waiting on a provider), and when.
typedef FocusAway = ({
  String agentId,
  String chatId,
  String pipeId,
  DateTime since,
});

/// How long a sitting left for a conversation is kept: back within it,
/// focus mode opens on the same request; later, from the top.
const focusSittingKeptFor = Duration(hours: 1);

/// Where focus mode on [backend]'s Claktory was left for, while that
/// sitting is still kept; null otherwise, and once focus mode is back.
FocusAway? focusAwayOf(Backend backend) {
  final mode = _focusModeOf(backend);
  return mode._awayStillKept && !mode.value ? mode.away.value : null;
}

/// Changes as [focusAwayOf] can: focus mode on or off, or left for a
/// conversation.
Listenable focusAwayChanges(Backend backend) {
  final mode = _focusModeOf(backend);
  return Listenable.merge([mode, mode.away]);
}

/// Leaves focus mode on purpose for [item]'s conversation (Go to
/// conversation), keeping its sitting for [focusSittingKeptFor]: the
/// conversation shows "Back to Needs you", and that, Back, Esc and ⌘⇧N
/// come back to the same request.
void leaveFocusModeForConversation(BuildContext context, NeedsYouItem item) {
  final backend = AppScope.of(context);
  final agent = backend.workspace.agent(item.agentId);
  _keepAway(
    backend,
    agentId: item.agentId,
    chatId: item.chatId,
    // A pipe's liaison's conversation shows in its pipe.
    pipeId: item.pipeId.isNotEmpty ? item.pipeId : agent?.pipeId ?? '',
  );
  openNeedsYouItem(context, item, closePage: false);
}

/// Leaves focus mode on purpose for [agentId]'s conversation, to open
/// something beside it that can't show over the stage (its browser), the
/// sitting kept as [leaveFocusModeForConversation] keeps it. Outside focus
/// mode, nothing changes.
void leaveFocusModeForAgent(BuildContext context, String agentId) {
  final backend = AppScope.of(context);
  if (!_focusModeOf(backend).value) return;
  _keepAway(backend, agentId: agentId, chatId: '', pipeId: '');
  if (backend.workspace.workspace.selectedAgentId != agentId) {
    fireAndLog(backend.selectAgent(agentId));
  }
}

/// Opens what History's [record] is about from focus mode: a sealed file
/// over the stage, focus mode staying; anything else as
/// [leaveFocusModeForConversation] does, its sitting kept.
void leaveFocusModeForRecord(BuildContext context, NeedsYouRecord record) {
  if (record.sealedPath.isNotEmpty &&
      openOverStage(context, record.sealedPath, agentId: record.agentId)) {
    return;
  }
  final backend = AppScope.of(context);
  final agent = backend.workspace.agent(record.agentId);
  _keepAway(
    backend,
    agentId: record.agentId,
    chatId: record.chatId,
    pipeId: record.pipeId.isNotEmpty ? record.pipeId : agent?.pipeId ?? '',
  );
  openHistoryRecord(context, record);
}

void _keepAway(
  Backend backend, {
  required String agentId,
  required String chatId,
  required String pipeId,
}) {
  final mode = _focusModeOf(backend);
  if (mode.value && mode._session != null) {
    mode._keepAway((
      agentId: agentId,
      chatId: chatId,
      pipeId: pipeId,
      since: clock.now(),
    ));
  }
  setFocusMode(backend, false);
}

final _focusModes = Expando<_FocusMode>();

_FocusMode _focusModeOf(Backend backend) =>
    _focusModes[backend] ??= _FocusMode(backend);

/// Whether this device is in focus mode on [backend]'s Claktory.
ValueListenable<bool> focusModeOf(Backend backend) => _focusModeOf(backend);

/// The sitting focus mode shows on [backend]'s Claktory; null while it's
/// off.
FocusSession? focusSessionOf(Backend backend) {
  final mode = _focusModeOf(backend);
  return mode.value ? mode._session : null;
}

/// Focus mode on or off on this device.
void setFocusMode(Backend backend, bool on) => _focusModeOf(backend).set(on);

/// Into focus mode, from the sidebar's Needs you, the chip, the page's
/// Focus mode, the View menu or ⌘⇧N; [at], with that request on the
/// stage (the chip's: its conversation's own).
void openFocusMode(BuildContext context, {String? at}) {
  final backend = AppScope.of(context);
  if (at != null) backend.needsYouCard.value = at;
  // An iPad's sidebar over the window goes, as for anything chosen there.
  WorkbenchScope.maybeOf(context)?.closeOverlay();
  setFocusMode(backend, true);
}

/// Whether Needs you is focus mode here: on a
/// computer and in an iPad's window at its wide tiers, the sidebar's Needs
/// you and the conversation's chip open it at once. A phone's layout (an
/// iPhone, an iPad in Slide Over or a narrow split) and Android keep the
/// Needs you page.
bool needsYouIsFocusMode(BuildContext context) =>
    defaultTargetPlatform != TargetPlatform.android && !isPhoneLayout(context);

/// The window, or focus mode over it (§3): the window stays as it was
/// underneath, out of sight and still, so leaving comes back to exactly
/// where the person was. ⌘⇧N turns it on and off anywhere in the window.
class FocusModeLayer extends StatefulWidget {
  const FocusModeLayer({super.key, required this.child, this.focus});

  final Widget child;

  /// Focus mode as this device lays it out (the iPad's tiers); null for
  /// the Mac's [NeedsYouFocus].
  final Widget Function(FocusSession session, VoidCallback leave)? focus;

  @override
  State<FocusModeLayer> createState() => _FocusModeLayerState();
}

class _FocusModeLayerState extends State<FocusModeLayer> {
  Backend? _backend;
  FocusSession? _session;

  @override
  void initState() {
    super.initState();
    // ⌘⇧N wherever the keys are, a field's or nothing's: the keyboard's
    // own handler, so nothing focused (or a field) can keep it.
    HardwareKeyboard.instance.addHandler(_key);
  }

  bool _key(KeyEvent event) {
    if (!focusModeKey.accepts(event, HardwareKeyboard.instance)) return false;
    // Not under a dialog or a page opened over the window.
    if (!mounted || ModalRoute.of(context)?.isCurrent == false) return false;
    final backend = _backend;
    if (backend == null) return false;
    setFocusMode(backend, _session == null);
    return true;
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final backend = AppScope.of(context);
    if (identical(backend, _backend)) return;
    final old = _backend;
    if (old != null) focusModeOf(old).removeListener(_changed);
    _backend = backend;
    focusModeOf(backend).addListener(_changed);
    _changed();
  }

  void _changed() {
    final backend = _backend!;
    final mode = _focusModeOf(backend);
    final on = mode.value;
    final old = _session;
    // Off, or another Claktory now: this layer lets the sitting go, and it
    // ends after the frame that no longer shows it, unless another layer
    // shows it by then; on, it takes the sitting there is, or a new one.
    if (old != null && (!on || !identical(old.backend, backend))) {
      _session = null;
      _focusModeOf(old.backend)._release();
    }
    if (on && _session == null) _session = mode._hold();
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    HardwareKeyboard.instance.removeHandler(_key);
    final backend = _backend;
    if (backend != null) focusModeOf(backend).removeListener(_changed);
    // A window built in this one's place (a resize across the phone's
    // layout) takes the sitting on; else it ends after this frame.
    if (_session case final session?) _focusModeOf(session.backend)._release();
    _session = null;
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final backend = _backend!;
    final session = _session;
    return Stack(
      fit: StackFit.expand,
      children: [
        Offstage(
          offstage: session != null,
          child: TickerMode(
            enabled: session == null,
            child: ExcludeFocus(
              excluding: session != null,
              child: _BehindFocusMode(
                behind: session != null,
                child: widget.child,
              ),
            ),
          ),
        ),
        if (session != null)
          widget.focus?.call(session, () => setFocusMode(backend, false)) ??
              NeedsYouFocus(
                session: session,
                leave: () => setFocusMode(backend, false),
              ),
      ],
    );
  }
}

/// Whether the window [FocusModeLayer] holds is out of sight behind focus
/// mode.
class _BehindFocusMode extends InheritedWidget {
  const _BehindFocusMode({required this.behind, required super.child});

  final bool behind;

  @override
  bool updateShouldNotify(_BehindFocusMode old) => behind != old.behind;
}

/// Whether [context] is in the window focus mode hides. What it floats
/// over the window from there (an expanded pane, in the window's overlay)
/// is hidden too: drawn by the overlay, it would cover focus mode, and
/// with the window's animations stopped it would never fade in, an
/// unseen pane taking every click.
bool behindFocusMode(BuildContext context) =>
    context.dependOnInheritedWidgetOfExactType<_BehindFocusMode>()?.behind ??
    false;
