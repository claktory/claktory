// Alerts kept in Needs you (Bruno 44236, from Matt; Secco's contract
// 44270; Lucy's needs-you-cards.md §3.9; Trish's words 44382): an agent's
// notify_person, or Claktory's own, waits in Needs you until the person
// reads it, so none is lost with its notification. Nothing waits on a
// decision, so an alert is a light row of its own, never a card: who sent
// it and when, Urgent when it is, its title and words whole, and Mark as
// read. Urgent ones stand alone above the cards; the rest go under them,
// under Alerts, three or more from one agent folded into one row.
//
// What's unread is the backend's (Workspace.alerts); reading one sends
// ReadAlerts, and it leaves for History. The app keeps only what this
// page showed and read here, to mark it Read until the person leaves.
import 'dart:async' show unawaited;
import 'dart:math' as math;

import 'package:flutter/semantics.dart' show CustomSemanticsAction;
import 'package:flutter/widgets.dart';

import 'ask_card.dart' show cardTime;
import 'mobile/haptics.dart' show Haptics;
import 'mobile/presentation.dart' show SheetAction, showActions;
import 'usage.dart' show formatAge;
import 'backend.dart';
import 'characters/character.dart';
import 'controls.dart';
import 'decision.dart' show CardRow;
import 'identity.dart';
import 'inbox.dart' show NeedsYouItem, NeedsYouKind;
import 'mobile/drawer.dart' show largeText;
import 'name_role_line.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'security_settings.dart' show securitySection, turnOffContainment;

/// From how many alerts one agent's (none urgent) fold into one row.
const alertFoldAt = 3;

/// How many alerts wait, each counted once (the badge's): all of them,
/// though Workspace.alerts holds only the newest 100.
int unreadAlerts(Workspace workspace) =>
    math.max(workspace.alertsUnread, workspace.alerts.length);

/// The alerts as Needs you items, newest first: each urgent one alone,
/// then the rest, one item each, or one per sender that has
/// [alertFoldAt] or more.
List<NeedsYouItem> alertItems(Workspace workspace) {
  final newest = workspace.alerts.reversed.toList();
  final counts = <String, int>{};
  for (final alert in newest) {
    if (!alert.urgent) counts[alert.agentId] = (counts[alert.agentId] ?? 0) + 1;
  }
  final folded = <String>{};
  final rest = <NeedsYouItem>[];
  for (final alert in newest) {
    if (alert.urgent) continue;
    if ((counts[alert.agentId] ?? 0) < alertFoldAt) {
      rest.add(NeedsYouItem.alert(alert.agentId, alert.id));
    } else if (folded.add(alert.agentId)) {
      rest.add(NeedsYouItem.alertGroup(alert.agentId));
    }
  }
  return [
    for (final alert in newest)
      if (alert.urgent) NeedsYouItem.alert(alert.agentId, alert.id),
    ...rest,
  ];
}

/// The alerts [item] stands for among [known] (unread ones, and those read
/// here), newest first.
List<Alert> alertsOf(Iterable<Alert> known, NeedsYouItem item) {
  final alerts = [
    for (final alert in known)
      if (item.kind == NeedsYouKind.alert
          ? alert.id == item.sessionId
          : item.kind == NeedsYouKind.alertGroup &&
                !alert.urgent &&
                alert.agentId == item.agentId)
        alert,
  ];
  alerts.sort((a, b) => b.sentMs.compareTo(a.sentMs));
  return alerts;
}

/// Whether [item] is an urgent alert: it goes above the cards.
bool isUrgentAlert(Iterable<Alert> known, NeedsYouItem item) =>
    item.kind == NeedsYouKind.alert &&
    alertsOf(known, item).any((alert) => alert.urgent);

/// Whether this device can mark [alert] read: Claktory's alert about this
/// device itself only the person's other devices can.
bool readableHere(Backend backend, Alert alert) =>
    alert.deviceId.isEmpty || alert.deviceId != backend.deviceId;

/// Claktory's own alerts about containing agents' commands: that it's on,
/// that it can't be here, or that commands stopped. They open Settings →
/// Security.
bool securityAlert(Alert alert) =>
    alert.containment ||
    alert.containmentNotice != ContainmentNotice.CONTAINMENT_NOTICE_NONE;

/// What an alert about this device says in Mark as read's place.
const aboutThisDevice =
    'This alert is about this device. Mark it read on another of your '
    'devices.';

/// Who sent [alert], as it was sent: its agent's name then, or this
/// Claktory's for its own.
String alertFrom(Alert alert) => alert.fromName.isNotEmpty
    ? alert.fromName
    : alert.agentId.isEmpty
    ? 'Claktory'
    : 'An agent';

/// What [alert] says in a line, for find and focus mode's queue: its
/// title, or that it's in its agent's conversation when withheld.
String alertSummary(Alert alert) => alert.withheld
    ? withheldTitle(alertFrom(alert))
    : alert.title.isEmpty
    ? alert.text
    : alert.title;

/// A withheld alert's words: who sent it, never what it says (its agent
/// had read a web page or another Claktory's words).
String withheldTitle(String from) => '$from sent you an alert';

/// Where a withheld alert's words are.
String withheldLine(String from) => "Read it in $from's conversation.";

/// Opens [alert]'s agent's conversation at it (its pipe's, for a liaison),
/// leaving Needs you; Claktory's own has none.
void openAlert(BuildContext context, Alert alert) {
  if (securityAlert(alert)) {
    AppScope.openSettingsAt(context, securitySection);
    return;
  }
  if (alert.agentId.isEmpty) return;
  final backend = AppScope.of(context);
  final agent = backend.workspace.workspace.agents
      .where((agent) => agent.id == alert.agentId)
      .firstOrNull;
  if (agent == null) return;
  AppScope.closePage(context);
  fireAndLog(() async {
    if (agent.pipeId.isNotEmpty) {
      await backend.selectPipe(agent.pipeId);
    } else {
      await backend.selectAgent(agent.id);
    }
    if (alert.seq > 0) backend.reveal.reachSeq(agent.id, alert.seq.toInt());
  }());
}

/// An alert in Needs you, or several from one agent folded: a light row,
/// no frame, no field and no primary button (§3.9).
class NeedsYouAlert extends StatelessWidget {
  const NeedsYouAlert({
    super.key,
    required this.item,
    required this.alerts,
    required this.unread,
    required this.open,
    required this.onToggle,
    required this.onRead,
    this.highlighted = false,
  });

  final NeedsYouItem item;

  /// What it stands for, newest first ([alertsOf]).
  final List<Alert> alerts;

  /// The ids of those still unread.
  final Set<String> unread;

  /// A fold, opened in place.
  final bool open;
  final VoidCallback onToggle;

  /// Reads these (Mark as read, opening one).
  final ValueChanged<List<Alert>> onRead;

  /// Just opened from its notification: it stands out a moment.
  final bool highlighted;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final child = item.kind == NeedsYouKind.alertGroup
        ? _group(context)
        : alerts.isEmpty
        ? const SizedBox.shrink()
        : _AlertLine(
            alert: alerts.first,
            read: !unread.contains(alerts.first.id),
            onRead: () => onRead([alerts.first]),
          );
    return AnimatedContainer(
      duration: Motion.base,
      curve: Curves.easeOut,
      decoration: BoxDecoration(
        color: highlighted
            ? palette.signal.withValues(alpha: 0.12)
            : const Color(0x00000000),
        borderRadius: BorderRadius.circular(Radii.panel),
      ),
      child: child,
    );
  }

  Widget _group(BuildContext context) {
    final palette = Palette.of(context);
    final latest = alerts.firstOrNull;
    final left = [
      for (final alert in alerts)
        if (unread.contains(alert.id)) alert,
    ];
    final backend = AppScope.of(context);
    final readable = [
      for (final alert in left)
        if (readableHere(backend, alert)) alert,
    ];
    final from = latest == null ? 'Claktory' : alertFrom(latest);
    final header = Semantics(
      button: true,
      expanded: open,
      child: Pressable(
        onTap: onToggle,
        builder: (context, hovered) => Container(
          constraints: const BoxConstraints(minHeight: 48),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.m,
            vertical: Space.s,
          ),
          decoration: BoxDecoration(
            color: hovered ? palette.hover : null,
            borderRadius: BorderRadius.circular(Radii.panel),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              _Sender(agentId: item.agentId, read: left.isEmpty),
              const SizedBox(width: Space.s + 2),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    NameRoleLine(
                      name: from,
                      role: alertRole(context, item.agentId),
                      after: [
                        TextSpan(
                          text:
                              ' · ${alerts.length} '
                              '${alerts.length == 1 ? 'alert' : 'alerts'}',
                        ),
                      ],
                      wrap: largeText(context),
                      style: TextStyles.label.copyWith(
                        color: left.isEmpty ? palette.textMuted : palette.text,
                        fontWeight: FontWeight.w600,
                      ),
                      roleStyle: TextStyles.label.copyWith(
                        color: palette.textMuted,
                        fontWeight: FontWeight.w400,
                      ),
                    ),
                    if (latest != null)
                      Text(
                        alertSummary(latest),
                        maxLines: largeText(context) ? null : 2,
                        overflow: largeText(context)
                            ? null
                            : TextOverflow.ellipsis,
                        style: TextStyles.body.copyWith(
                          color: palette.textMuted,
                        ),
                      ),
                  ],
                ),
              ),
              const SizedBox(width: Space.s),
              if (left.isEmpty)
                Padding(
                  padding: const EdgeInsets.only(right: Space.s, top: 2),
                  child: _ReadMark(),
                ),
              Padding(
                padding: const EdgeInsets.only(top: 4),
                child: AnimatedRotation(
                  turns: open ? 0.25 : 0,
                  duration: Motion.fast,
                  curve: Curves.easeOut,
                  child: Chevron(
                    color: hovered ? palette.textMuted : palette.textFaint,
                    down: false,
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
    return AnimatedSize(
      duration: Motion.base,
      curve: Curves.easeOut,
      alignment: Alignment.topCenter,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          header,
          if (open) ...[
            for (final alert in alerts)
              Padding(
                // Under the fold's own sender, its alerts without one; at
                // the largest text, the whole width for their words.
                padding: EdgeInsets.only(
                  left: largeText(context) ? 0 : 24 + Space.s + 2,
                ),
                child: _AlertLine(
                  alert: alert,
                  read: !unread.contains(alert.id),
                  onRead: () => onRead([alert]),
                  sender: false,
                ),
              ),
            if (readable.length > 1)
              Padding(
                // Its words at the rows' text edge.
                padding: EdgeInsets.fromLTRB(
                  (largeText(context) ? 0 : 24 + Space.s + 2) + Space.m,
                  0,
                  Space.m,
                  Space.s,
                ),
                child: Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: _QuietButton(
                    label: 'Mark all ${readable.length} as read',
                    onPressed: () => onRead(readable),
                  ),
                ),
              ),
          ],
        ],
      ),
    );
  }
}

/// "Also from Fugo and Pericolo", "Also from Fugo, Pericolo and June": the
/// agents whose alerts about the same thing folded into [alert], in the
/// order they came.
String alsoFromLine(Alert alert) => switch (alert.alsoFrom) {
  [] => '',
  [final one] => 'Also from $one',
  [...final rest, final last] => 'Also from ${rest.join(', ')} and $last',
};

/// The role of the agent [agentId] that sent an alert, to show beside its
/// name (§3.10); empty for Claktory's own, and an agent with none.
String alertRole(BuildContext context, String agentId) {
  if (agentId.isEmpty) return '';
  return AppScope.of(context).workspace.agent(agentId)?.role.trim() ?? '';
}

/// Whose conversation [alert] opens: its agent's name now, or as sent.
String alertAgentName(BuildContext context, Alert alert) =>
    AppScope.of(context).workspace.agent(alert.agentId)?.name ??
    alertFrom(alert);

/// When [ms] was, exactly: "15:05", or "Yesterday 15:05".
String _exactTime(BuildContext context, int ms) => cardTime(context, ms);

/// How long ago [ms] was, as a screen reader says it: "5 minutes ago".
String _spokenAge(int ms, DateTime now) {
  final age = now.difference(DateTime.fromMillisecondsSinceEpoch(ms));
  String unit(int n, String one) => n == 1 ? '1 $one ago' : '$n ${one}s ago';
  if (age.inMinutes < 1) return 'just now';
  if (age.inHours < 1) return unit(age.inMinutes, 'minute');
  if (age.inDays < 1) return unit(age.inHours, 'hour');
  return unit(age.inDays, 'day');
}

/// One alert: who and when (Urgent in danger), its title and words whole,
/// and Mark as read, or Read once it is. Clicked, it opens its agent's
/// conversation at it, which reads it.
class _AlertLine extends StatelessWidget {
  const _AlertLine({
    required this.alert,
    required this.read,
    required this.onRead,
    this.sender = true,
  });

  final Alert alert;
  final bool read;
  final VoidCallback onRead;

  /// With who sent it at its start; not in a fold, whose row has it.
  final bool sender;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final from = alertFrom(alert);
    final sent = alert.sentMs.toInt();
    final security = securityAlert(alert);
    final backend = AppScope.of(context);
    final local = backend.localBackend && backend.target == null;
    final opens = alert.agentId.isNotEmpty || security;
    final here = readableHere(AppScope.of(context), alert);
    // A phone, or an iPad window as narrow: a row that opens ends with ›,
    // as iOS's rows do, and Mark as read goes under the words.
    final compactTouch =
        opens &&
        touchFirst(context) &&
        (isPhoneLayout(context) || MediaQuery.sizeOf(context).width < 600);
    final lineStyle = TextStyles.label.copyWith(
      color: read ? palette.textMuted : palette.text,
      fontWeight: FontWeight.w600,
    );
    // Urgent first, so it never starts a wrapped line with its separator
    // (Lucy); then who, with its role beside it (§3.10), and when.
    final urgent = <InlineSpan>[
      if (alert.urgent) ...[
        TextSpan(
          text: 'Urgent',
          style: TextStyles.caption.copyWith(
            color: palette.danger,
            fontWeight: FontWeight.w600,
          ),
        ),
        if (sender || sent > 0)
          TextSpan(
            text: ' · ',
            style: TextStyles.caption.copyWith(
              color: palette.textFaint,
              fontWeight: FontWeight.w400,
            ),
          ),
      ],
    ];
    final when = <InlineSpan>[
      if (sent > 0) _when(context, sent, lead: sender ? ' · ' : ''),
    ];
    final words = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (sender)
          NameRoleLine(
            before: urgent,
            // On this computer, Claktory's own; elsewhere, the computer
            // it's about.
            name: security && local ? 'Claktory' : from,
            role: security ? 'Security' : alertRole(context, alert.agentId),
            after: when,
            wrap: largeText(context),
            style: lineStyle,
            roleStyle: TextStyles.label.copyWith(
              color: palette.textMuted,
              fontWeight: FontWeight.w400,
            ),
          )
        else
          Text.rich(
            TextSpan(
              children: [
                if (alert.urgent) ...[
                  TextSpan(
                    text: 'Urgent',
                    style: TextStyles.caption.copyWith(
                      color: palette.danger,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  if (sender || sent > 0)
                    TextSpan(
                      text: ' · ',
                      style: TextStyles.caption.copyWith(
                        color: palette.textFaint,
                        fontWeight: FontWeight.w400,
                      ),
                    ),
                ],
                if (sender) TextSpan(text: from),
                if (sent > 0) _when(context, sent, lead: sender ? ' · ' : ''),
              ],
            ),
            style: TextStyles.label.copyWith(
              color: read ? palette.textMuted : palette.text,
              fontWeight: FontWeight.w600,
            ),
          ),
        if (alert.withheld) ...[
          Text(
            withheldTitle(from),
            style: TextStyles.body.copyWith(
              color: read ? palette.textMuted : palette.text,
              fontWeight: FontWeight.w500,
            ),
          ),
          Text(
            withheldLine(from),
            style: TextStyles.body.copyWith(color: palette.textMuted),
          ),
          if (opens)
            Padding(
              padding: const EdgeInsets.only(top: Space.xs),
              child: Align(
                alignment: AlignmentDirectional.centerStart,
                child: _QuietButton(
                  label: 'Go to conversation',
                  onPressed: () => _open(context),
                ),
              ),
            ),
        ] else ...[
          if (alert.title.isNotEmpty)
            Text(
              alert.title,
              style: TextStyles.body.copyWith(
                color: read ? palette.textMuted : palette.text,
                fontWeight: FontWeight.w500,
              ),
            ),
          if (alert.text.isNotEmpty)
            Text(
              alert.text,
              style: TextStyles.body.copyWith(color: palette.textMuted),
            ),
          // Others' alerts about the same thing, folded into this one
          // Their words aren't kept, only who.
          if (alert.alsoFrom.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(top: 2),
              child: Text(
                alsoFromLine(alert),
                style: TextStyles.caption.copyWith(color: palette.textFaint),
              ),
            ),
          // Commands stopped: turn containment off, or go to the fix.
          if (alert.containment && !read)
            Padding(
              padding: const EdgeInsets.only(top: Space.s),
              child: CardRow(
                quiet: [
                  Button(
                    label: 'Turn off containment…',
                    filled: true,
                    onPressed: () => fireAndLog(
                      turnOffContainment(context, AppScope.of(context)),
                    ),
                  ),
                ],
                primary: Button(
                  label: 'Open Settings',
                  primary: true,
                  onPressed: () => openAlert(context, alert),
                ),
              ),
            ),
        ],
        if (!read && !here)
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: Text(
              aboutThisDevice,
              style: TextStyles.caption.copyWith(color: palette.textFaint),
            ),
          ),
      ],
    );
    final trailing = read
        ? Padding(padding: const EdgeInsets.only(top: 2), child: _ReadMark())
        : here
        ? _QuietButton(label: 'Mark as read', onPressed: onRead)
        : null;
    final stacked = largeText(context) || compactTouch;
    final row = Container(
      constraints: const BoxConstraints(minHeight: 48),
      padding: const EdgeInsets.symmetric(
        horizontal: Space.m,
        vertical: Space.s,
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (sender) ...[
            _Sender(
              agentId: alert.agentId,
              read: read,
              icon: !security
                  ? null
                  : switch (alert.containmentNotice) {
                      _ when alert.containment => 'shield-alert',
                      ContainmentNotice.CONTAINMENT_NOTICE_TURNED_ON ||
                      ContainmentNotice.CONTAINMENT_NOTICE_ON => 'shield',
                      _ => 'shield-alert',
                    },
              danger: alert.containment && !read,
            ),
            const SizedBox(width: Space.s + 2),
          ],
          Expanded(
            child: stacked
                // At the largest text, Mark as read under the words: beside
                // them there's no room.
                ? Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    spacing: Space.xs,
                    children: [words, ?trailing],
                  )
                : words,
          ),
          if (!stacked && trailing != null) ...[
            const SizedBox(width: Space.m),
            trailing,
          ],
          if (compactTouch) ...[
            const SizedBox(width: Space.s),
            Padding(
              padding: const EdgeInsets.only(top: 2),
              child: Chevron(color: palette.textFaint, down: false),
            ),
          ],
        ],
      ),
    );
    // Its age ticks, as the requests' do.
    final ticking = Ticking(active: sent > 0, builder: (_, _) => row);
    final markable = !read && here;
    final readAction = markable
        ? {const CustomSemanticsAction(label: 'Mark as read'): onRead}
        : null;
    if (!opens) {
      return _SwipeToRead(
        onRead: markable ? onRead : null,
        child: Semantics(customSemanticsActions: readAction, child: ticking),
      );
    }
    final agent = alertAgentName(context, alert);
    return _SwipeToRead(
      onRead: markable ? onRead : null,
      child: HoverCard(
        card: (context) => ValueListenableBuilder(
          valueListenable: _onTime,
          builder: (context, onTime, _) => Text(
            onTime && sent > 0
                ? _exactTime(context, sent)
                : security
                ? 'Open Settings → Security'
                : "Go to $agent's conversation",
            style: TextStyles.caption.copyWith(color: palette.textMuted),
          ),
        ),
        child: Semantics(
          button: true,
          hint: security
              ? 'Opens Settings → Security.'
              : "Opens $agent's conversation.",
          customSemanticsActions: readAction,
          child: Pressable(
            onTap: () => _open(context),
            builder: (context, hovered) => DecoratedBox(
              decoration: BoxDecoration(
                color: hovered ? palette.hover : null,
                borderRadius: BorderRadius.circular(Radii.panel),
              ),
              child: ticking,
            ),
          ),
        ),
      ),
    );
  }

  /// Whether the pointer is on the row's time: its tooltip says when
  /// exactly, else where a click goes.
  static final _onTime = ValueNotifier(false);

  /// When it came, as the requests' ages read ("12 min ago"), the exact
  /// time under the pointer and read out with it.
  InlineSpan _when(BuildContext context, int sent, {required String lead}) {
    final now = DateTime.now();
    final age = formatAge(sent, now);
    return TextSpan(
      text: '$lead$age',
      semanticsLabel:
          ', ${_spokenAge(sent, now)}, ${_exactTime(context, sent)}',
      onEnter: (_) => _onTime.value = true,
      onExit: (_) => _onTime.value = false,
      style: TextStyles.caption.copyWith(
        color: Palette.of(context).textFaint,
        fontWeight: FontWeight.w400,
      ),
    );
  }

  /// Opening it reads it, where it can be read; not commands stopping,
  /// which waits until it's fixed or containment is off.
  void _open(BuildContext context) {
    if (!read &&
        !alert.containment &&
        readableHere(AppScope.of(context), alert)) {
      onRead();
    }
    openAlert(context, alert);
  }
}

/// Who sent it: its agent's character, or Claktory's cog for its own.
class _Sender extends StatelessWidget {
  const _Sender({
    required this.agentId,
    required this.read,
    this.icon,
    this.danger = false,
  });

  final String agentId;
  final bool read;

  /// A glyph of its own in the cog's place: a security alert's shield.
  final String? icon;

  /// In danger: commands stopped.
  final bool danger;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final agent = agentId.isEmpty
        ? null
        : AppScope.of(context).workspace.workspace.agents
              .where((agent) => agent.id == agentId)
              .firstOrNull;
    return SizedBox.square(
      dimension: 24,
      child: Center(
        child: agent != null
            ? AgentCharacter(agent: agent, size: 24)
            : icon != null
            ? ExtensionGlyph(
                icon: icon!,
                name: '',
                color: danger
                    ? palette.danger
                    : read
                    ? palette.textFaint
                    : palette.text,
              )
            : agentId.isEmpty
            ? CogGlyph(color: read ? palette.textFaint : palette.textMuted)
            : ExtensionGlyph(icon: 'user', name: '', color: palette.textFaint),
      ),
    );
  }
}

/// "Read", once it is.
class _ReadMark extends StatelessWidget {
  @override
  Widget build(BuildContext context) => Text(
    'Read',
    style: TextStyles.caption.copyWith(color: Palette.of(context).textFaint),
  );
}

/// Mark as read, Mark all as read, a withheld alert's Go to conversation:
/// small and filled, as every action a person can press looks, a finger's
/// target where touch comes first.
class _QuietButton extends StatelessWidget {
  const _QuietButton({required this.label, required this.onPressed});

  final String label;
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) =>
      Button(label: label, filled: true, onPressed: onPressed);
}

/// The Alerts heading under the requests: "Alerts · 2", with Mark all as
/// read once two or more alerts can be read here. It reads every alert
/// [alerts] holds that this device can, never the urgent ones above, which
/// each need a look. On a phone it asks first, as Mail does.
class AlertsHeading extends StatelessWidget {
  const AlertsHeading({super.key, required this.alerts, required this.onRead});

  /// The section's unread alerts (none urgent).
  final List<Alert> alerts;

  /// Reads these.
  final ValueChanged<List<Alert>> onRead;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final readable = [
      for (final alert in alerts)
        if (!alert.urgent && readableHere(backend, alert)) alert,
    ];
    final title = Semantics(
      header: true,
      child: Text(
        alerts.isEmpty ? 'Alerts' : 'Alerts · ${alerts.length}',
        style: TextStyles.label.copyWith(
          color: palette.textMuted,
          fontWeight: FontWeight.w600,
        ),
      ),
    );
    if (readable.length < 2) return title;
    final button = _QuietButton(
      label: 'Mark all as read',
      onPressed: () => unawaited(_readAll(context, readable)),
    );
    // At the largest text the button goes under the words.
    if (largeText(context)) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        spacing: Space.xs,
        children: [title, button],
      );
    }
    return Row(
      children: [
        Expanded(child: title),
        const SizedBox(width: Space.m),
        button,
      ],
    );
  }

  Future<void> _readAll(BuildContext context, List<Alert> readable) async {
    if (isPhoneLayout(context)) {
      final sure = await showActions<bool>(
        context,
        actions: [SheetAction('Mark ${readable.length} alerts as read', true)],
      );
      if (sure != true) return;
    }
    onRead(readable);
  }
}

/// An alert swiped leading to trailing marks it read, as Mail does, on a
/// touch screen: a short swipe shows "Read", which a tap confirms; a full
/// one reads it at once, felt as it passes the threshold. It starts only
/// away from the screen's edge, which is Back's. Nothing where it can't be
/// read here ([onRead] null), or with a pointer.
class _SwipeToRead extends StatefulWidget {
  const _SwipeToRead({required this.onRead, required this.child});

  final VoidCallback? onRead;
  final Widget child;

  @override
  State<_SwipeToRead> createState() => _SwipeToReadState();
}

/// How far from the screen's edge a swipe must start.
const _swipeEdge = 24.0;

/// How wide the "Read" action shows, swiped open.
const _readWidth = 88.0;

class _SwipeToReadState extends State<_SwipeToRead> {
  var _offset = 0.0;
  var _dragging = false;
  var _past = false;

  /// Whether this swipe began away from the edge.
  var _counts = false;

  double _full(BuildContext context) => context.size?.width ?? 400;

  void _start(DragStartDetails details) {
    _counts = details.globalPosition.dx > _swipeEdge;
    _past = false;
    if (_counts) setState(() => _dragging = true);
  }

  void _update(DragUpdateDetails details) {
    if (!_counts) return;
    final full = _full(context);
    final offset = math.max(0.0, math.min(full, _offset + details.delta.dx));
    final past = offset > full * 0.6;
    if (past != _past) {
      _past = past;
      if (past) unawaited(Haptics.light());
    }
    setState(() => _offset = offset);
  }

  void _end(DragEndDetails details) {
    if (!_counts) return;
    _counts = false;
    if (_past) {
      setState(() {
        _dragging = false;
        _offset = _full(context);
      });
      widget.onRead?.call();
      return;
    }
    setState(() {
      _dragging = false;
      _offset = _offset > _readWidth / 2 ? _readWidth : 0;
    });
  }

  @override
  void didUpdateWidget(_SwipeToRead old) {
    super.didUpdateWidget(old);
    if (widget.onRead == null) _offset = 0;
  }

  @override
  Widget build(BuildContext context) {
    if (widget.onRead == null || !touchFirst(context)) return widget.child;
    final palette = Palette.of(context);
    final reduce = MediaQuery.disableAnimationsOf(context);
    return GestureDetector(
      behavior: HitTestBehavior.translucent,
      onHorizontalDragStart: _start,
      onHorizontalDragUpdate: _update,
      onHorizontalDragEnd: _end,
      child: Stack(
        children: [
          if (_offset > 0)
            Positioned.fill(
              child: ExcludeSemantics(
                child: Pressable(
                  onTap: () {
                    setState(() => _offset = 0);
                    widget.onRead?.call();
                  },
                  builder: (context, _) => Container(
                    alignment: AlignmentDirectional.centerStart,
                    padding: const EdgeInsets.only(left: Space.l),
                    decoration: BoxDecoration(
                      color: palette.signal.withValues(alpha: 0.18),
                      borderRadius: BorderRadius.circular(Radii.panel),
                    ),
                    child: Text(
                      'Read',
                      style: TextStyles.label.copyWith(
                        color: palette.text,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                ),
              ),
            ),
          AnimatedContainer(
            duration: _dragging || reduce ? Duration.zero : Motion.fast,
            curve: Curves.easeOut,
            transform: Matrix4.translationValues(_offset, 0, 0),
            child: ColoredBox(color: palette.canvas, child: widget.child),
          ),
        ],
      ),
    );
  }
}
