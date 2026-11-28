import 'dart:async';

import 'package:fixnum/fixnum.dart';
import 'package:flutter/widgets.dart';

import 'approve_elsewhere.dart' show approvesElsewhere;
import 'backend.dart';
import 'claktory_identity.dart' show claktoryNameInText;
import 'controls.dart';
import 'open_place.dart';
import 'devices.dart' show deviceAdded, pairedOn, removeDevice;
import 'identity.dart';
import 'message_time.dart' show clockTime, dayLine;
import 'mobile/drawer.dart' show largeText;
import 'mobile/metrics.dart' show Metrics, TypeScale;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'selection.dart' show Unselectable;
import 'settings_view.dart' show SectionSearch, SettingRequests;
import 'usage.dart' show formatAge;
import 'visible_codes.dart' show visibleCodes;

/// Whether this Claktory keeps Device activity.
bool deviceActivityAvailable(Workspace workspace) => workspace.deviceActivity;

/// Settings → Device activity: everything the person's devices did on this
/// Claktory in the last 90 days, newest first, as the backend recorded it
/// (ListDeviceActivity), one device's or every device's, with a search of
/// its own. Asked for each time it shows and kept up to date while it does;
/// nothing is kept.
class DeviceActivitySettings extends StatefulWidget {
  const DeviceActivitySettings({super.key});

  @override
  State<DeviceActivitySettings> createState() => _DeviceActivityState();
}

class _DeviceActivityState extends State<DeviceActivitySettings>
    with SettingRequests {
  late final Backend _backend = AppScope.of(context);
  final _search = TextEditingController();
  final _field = FocusNode(debugLabel: 'Search activity');
  Timer? _typing;
  StreamSubscription<DeviceActivity>? _live;
  SectionSearch? _sectionSearch;

  /// On a phone, whether the search field is open.
  var _searching = false;

  /// What's shown: the rows newest first, their sessions, every device,
  /// and whether older rows remain.
  var _rows = <DeviceActivityRow>[];
  final _sessions = <Int64, DeviceSession>{};
  var _devices = <ActivityDevice>[];
  var _more = false;

  var _loading = true;
  String? _failed;

  /// Which ask is the latest: an answer to an older one is dropped.
  var _asked = 0;

  /// The device shown ([ActivityDevice.id]); "" for every device.
  String get _device => _backend.activityDevice.value;

  @override
  void initState() {
    super.initState();
    _search.addListener(_searchChanged);
    _backend.activityDevice.addListener(_load);
    _backend.connected.addListener(_reconnected);
    _live = _backend.deviceActivityUpdates.listen(_merge);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _load();
    });
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final search = SectionSearch.maybeOf(context);
    if (search == _sectionSearch) return;
    _sectionSearch?.release(_field);
    _sectionSearch = search?..take(field: _field, words: _search);
  }

  @override
  void dispose() {
    _sectionSearch?.release(_field);
    _backend.activityDevice.removeListener(_load);
    _backend.connected.removeListener(_reconnected);
    unawaited(_live?.cancel());
    // No longer watched; next time it opens on every device.
    if (_backend.connected.value) {
      fireAndLog(_backend.listDeviceActivity(limit: 1).then((_) {}));
    }
    _backend.activityDevice.value = '';
    _typing?.cancel();
    _search.dispose();
    _field.dispose();
    super.dispose();
  }

  /// Back after the connection dropped: the watch ended with it.
  void _reconnected() {
    if (_backend.connected.value && mounted) _load();
  }

  void _searchChanged() {
    _typing?.cancel();
    _typing = Timer(const Duration(milliseconds: 300), () {
      if (mounted) _load();
    });
  }

  /// The newest page for the device and search, watched from now on;
  /// [earlier], the page before what's shown.
  Future<void> _load({bool earlier = false}) async {
    final asked = ++_asked;
    setState(() {
      _loading = true;
      _failed = null;
    });
    try {
      final page = await _backend.listDeviceActivity(
        deviceId: _device,
        beforeId: earlier && _rows.isNotEmpty ? _rows.last.id.toInt() : 0,
        search: _search.text.trim(),
        watch: !earlier,
      );
      if (!mounted || asked != _asked) return;
      setState(() {
        _rows = earlier ? [..._rows, ...page.rows] : page.rows.toList();
        if (!earlier) _sessions.clear();
        for (final session in page.sessions) {
          _sessions[session.id] = session;
        }
        _devices = page.devices;
        _more = page.more;
        _loading = false;
      });
    } on RequestFailure catch (error) {
      if (!mounted || asked != _asked) return;
      setState(() {
        _failed = error.message;
        _loading = false;
      });
    }
  }

  /// What's new or changed while watched: merged by id.
  void _merge(DeviceActivity update) {
    if (!mounted || _loading) return;
    final device = _device;
    setState(() {
      final byId = {for (final row in _rows) row.id: row};
      for (final row in update.rows) {
        if (device.isNotEmpty && row.deviceId != device) continue;
        byId[row.id] = row;
      }
      _rows = byId.values.toList()..sort((a, b) => b.id.compareTo(a.id));
      for (final session in update.sessions) {
        if (device.isNotEmpty && session.deviceId != device) continue;
        _sessions[session.id] = session;
      }
      if (update.devices.isNotEmpty) _devices = update.devices;
    });
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final phone = isPhoneLayout(context);
    final now = DateTime.now();
    final device = _devices.where((each) => each.id == _device).firstOrNull;
    final filter = _DeviceFilter(
      devices: _devices,
      chosen: _device,
      onChanged: (id) => _backend.activityDevice.value = id,
    );
    final field = Unselectable(
      child: TextField(
        controller: _search,
        focusNode: _field,
        autofocus: phone && _searching,
        placeholder: 'Search activity',
        semanticsLabel: 'Search activity',
      ),
    );
    final items = activityItems(
      rows: _rows,
      sessions: _sessions.values,
      oneDevice: _device.isNotEmpty,
      now: now,
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          'Everything your devices did on ${claktoryNameInText(_backend)} '
          'in the last 90 days, newest first. Only your devices can see it, '
          'not your agents, and no device can change or clear it.',
          style: type.body.copyWith(color: palette.textMuted),
        ),
        const SizedBox(height: Space.m),
        if (phone && _searching)
          Row(
            children: [
              Expanded(child: field),
              const SizedBox(width: Space.s),
              Button(
                label: 'Cancel',
                onPressed: () => setState(() {
                  _searching = false;
                  _search.clear();
                }),
              ),
            ],
          )
        else
          Row(
            children: [
              if (phone) Flexible(child: filter) else filter,
              if (phone) ...[
                const Spacer(),
                GlyphButton(
                  label: 'Search activity',
                  active: false,
                  glyph: (color) =>
                      ExtensionGlyph(icon: 'search', name: '', color: color),
                  onTap: () => setState(() => _searching = true),
                ),
              ] else ...[
                const SizedBox(width: Space.s),
                Expanded(child: field),
              ],
            ],
          ),
        if (device != null) ...[
          const SizedBox(height: Space.m),
          _DeviceCard(
            device: device,
            paired: _backend.workspace.workspace.remote.devices
                .where((each) => each.id == device.id)
                .firstOrNull,
            now: now,
            onRemove: _remove,
          ),
          failureLine(palette),
        ],
        const SizedBox(height: Space.m),
        if (_failed case final why? when _rows.isEmpty)
          Wrap(
            spacing: Space.s,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Text(why, style: type.caption.copyWith(color: palette.danger)),
              Button(label: 'Try again', onPressed: _load),
            ],
          )
        else if (_rows.isEmpty)
          Text(
            _loading
                ? 'Loading…'
                : _search.text.trim().isEmpty
                ? 'No activity in the last 90 days.'
                : 'Nothing matches “${_search.text.trim()}”.',
            style: type.body.copyWith(color: palette.textFaint),
          ),
        for (final item in items)
          switch (item) {
            ActivityDay(:final day) => _DayHeading(day),
            ActivityAction(:final row) => _ActionRow(
              row: row,
              oneDevice: _device.isNotEmpty,
              device: _devices
                  .where((each) => each.id == row.deviceId)
                  .firstOrNull,
            ),
            ActivitySession(:final session, :final separator) => _SessionRow(
              session: session,
              separator: separator,
              device: _devices
                  .where((each) => each.id == session.deviceId)
                  .firstOrNull,
            ),
          },
        if (_rows.isNotEmpty && _more)
          Padding(
            padding: const EdgeInsets.only(top: Space.s),
            child: Align(
              alignment: Alignment.centerLeft,
              child: _loading
                  ? Text(
                      'Loading…',
                      style: type.caption.copyWith(color: palette.textFaint),
                    )
                  : Button(
                      label: 'Show earlier',
                      onPressed: () => _load(earlier: true),
                    ),
            ),
          ),
        if (_rows.isNotEmpty && _failed != null)
          Padding(
            padding: const EdgeInsets.only(top: Space.s),
            child: Text(
              _failed!,
              style: type.caption.copyWith(color: palette.danger),
            ),
          ),
        const SizedBox(height: Space.l),
        Text(
          'What an agent does shows under the device whose message started '
          "it. When an agent acts on another agent's work, such as a file it "
          "wrote, it can't always be traced to a device.",
          style: type.caption.copyWith(color: palette.textFaint),
        ),
      ],
    );
  }

  void _remove(ActivityDevice device) {
    final remote = _backend.workspace.workspace.remote;
    removeDevice(
      context,
      device.id,
      thisDevice: device.id == _backend.deviceId,
      machine: remote.machine,
      run: run,
    );
  }
}

/// One thing the list shows, in order.
sealed class ActivityItem {
  const ActivityItem();
}

/// A day's heading: "Today", "Yesterday", "Monday", "Mon 17 Nov".
final class ActivityDay extends ActivityItem {
  const ActivityDay(this.day);

  final String day;
}

/// A row of what a device did.
final class ActivityAction extends ActivityItem {
  const ActivityAction(this.row);

  final DeviceActivityRow row;
}

/// A device's connection: among the rows by when it began, or, for one
/// device, as the [separator] over the rows done in it.
final class ActivitySession extends ActivityItem {
  const ActivitySession(this.session, {required this.separator});

  final DeviceSession session;
  final bool separator;
}

/// What the list shows, newest first, under day headings. Every device's:
/// rows and sessions by when they happened. [oneDevice]'s: its rows, each
/// session's separator over the rows done in it, and the sessions it only
/// looked in.
List<ActivityItem> activityItems({
  required List<DeviceActivityRow> rows,
  required Iterable<DeviceSession> sessions,
  required bool oneDevice,
  required DateTime now,
}) {
  final items = <ActivityItem>[];
  String? day;
  void dayOf(int ms) {
    final heading = dayLine(ms, now);
    if (heading == day) return;
    day = heading;
    items.add(ActivityDay(heading));
  }

  if (oneDevice) {
    final byId = {for (final session in sessions) session.id: session};
    final withRows = {for (final row in rows) row.sessionId};
    // A session it only looked in has no rows: its separator alone, by
    // when it began.
    final merged = <(int, Object)>[
      for (final row in rows) (row.atMs.toInt(), row),
      for (final session in sessions)
        if (!withRows.contains(session.id)) (session.fromMs.toInt(), session),
    ]..sort((a, b) => b.$1.compareTo(a.$1));
    Int64? session;
    for (final (at, item) in merged) {
      final before = day;
      dayOf(at);
      final newDay = day != before;
      switch (item) {
        case DeviceSession():
          session = item.id;
          items.add(ActivitySession(item, separator: true));
        case DeviceActivityRow(:final sessionId):
          if (sessionId != session || newDay) {
            session = sessionId;
            if (byId[sessionId] case final shown?) {
              items.add(ActivitySession(shown, separator: true));
            }
          }
          items.add(ActivityAction(item));
      }
    }
    return items;
  }
  final merged = <(int, ActivityItem)>[
    for (final row in rows) (row.atMs.toInt(), ActivityAction(row)),
    for (final session in sessions)
      (session.fromMs.toInt(), ActivitySession(session, separator: false)),
  ]..sort((a, b) => b.$1.compareTo(a.$1));
  for (final (at, item) in merged) {
    dayOf(at);
    items.add(item);
  }
  return items;
}

/// A device as the menu and rows name it: the name it gave itself, on one
/// line, its hidden characters shown as code.
String activityDeviceName(String name) =>
    visibleCodes(name.replaceAll(RegExp(r'\s+'), ' ').trim());

/// A name a device or agent chose, as a row shows it: on one line, its
/// hidden characters shown as code, cut past 60 characters.
String activityName(String name) {
  final shown = activityDeviceName(name);
  final runes = shown.runes;
  return runes.length <= 60
      ? shown
      : '${String.fromCharCodes(runes.take(60))}…';
}

/// A row's line and the names in it to show bold, each as [activityName]
/// shows it.
(String, List<String>) activityLine(DeviceActivityRow row) {
  var text = activityDeviceName(row.text);
  final bold = <String>[];
  for (final name in row.bold) {
    final whole = activityDeviceName(name);
    final shown = activityName(name);
    if (shown != whole) text = text.replaceFirst(whole, shown);
    bold.add(shown);
  }
  return (text, bold);
}

/// What kind of device it is, in a word: "iPad", "Android phone", "Mac".
String activityDeviceKind(ActivityDevice device) => switch (device.platform) {
  'ipados' => 'iPad',
  'ios' => 'iPhone',
  'android' =>
    device.kind == DeviceKind.DEVICE_KIND_TABLET
        ? 'Android tablet'
        : 'Android phone',
  'macos' => 'Mac',
  'windows' => 'PC',
  'linux' => 'Linux computer',
  _ => switch (device.kind) {
    DeviceKind.DEVICE_KIND_PHONE => 'Phone',
    DeviceKind.DEVICE_KIND_TABLET => 'Tablet',
    _ => 'Computer',
  },
};

/// Opens Settings → Device activity, filtered to [device] ("" for every
/// device).
void openDeviceActivity(BuildContext context, {String device = ''}) {
  AppScope.of(context).activityDevice.value = device;
  AppScope.openSettingsAt(context, 'device-activity');
}

/// The Device menu's line for [device]: "Matt's iPad · iPad · allowed 2 Oct",
/// "Mac Studio · app", "Old phone · Android phone · removed".
String activityDeviceLine(ActivityDevice device, DateTime now) {
  final name = activityDeviceName(device.name);
  if (device.thisComputer) {
    return '$name · ${device.commands ? 'commands' : 'app'}';
  }
  return [
    name,
    activityDeviceKind(device),
    if (device.removedMs > 0)
      'removed'
    else if (device.addedMs > 0)
      'allowed ${pairedOn(device.addedMs.toInt(), now)}',
  ].join(' · ');
}

String _glyphOf(ActivityDevice? device) {
  if (device == null) return 'monitor-smartphone';
  if (device.commands) return 'terminal';
  return switch (device.kind) {
    DeviceKind.DEVICE_KIND_PHONE => 'smartphone',
    DeviceKind.DEVICE_KIND_TABLET => 'tablet',
    DeviceKind.DEVICE_KIND_LAPTOP => 'laptop-minimal',
    _ => 'monitor',
  };
}

/// Device: All ▾, or one device: every device with rows or paired now,
/// removed ones too, and the computer Claktory runs on twice (its app, its
/// commands).
class _DeviceFilter extends StatelessWidget {
  const _DeviceFilter({
    required this.devices,
    required this.chosen,
    required this.onChanged,
  });

  final List<ActivityDevice> devices;
  final String chosen;
  final ValueChanged<String> onChanged;

  @override
  Widget build(BuildContext context) {
    final now = DateTime.now();
    final phone = isPhoneLayout(context);
    final names = {
      for (final device in devices) device.id: activityDeviceName(device.name),
    };
    final local = devices.where((each) => each.thisComputer);
    final select = Select<String>(
      value: chosen,
      title: 'Device',
      options: [
        const SelectOption('', 'All devices'),
        for (final device in local)
          SelectOption(device.id, activityDeviceLine(device, now)),
        for (final device in devices)
          if (!device.thisComputer)
            SelectOption(device.id, activityDeviceLine(device, now)),
      ],
      shown: (id) => id.isEmpty
          ? 'Device: All'
          : 'Device: ${devices.where((each) => each.id == id).map((each) => each.thisComputer ? activityDeviceLine(each, now) : names[id]).firstOrNull ?? id}',
      onChanged: onChanged,
    );
    return phone ? select : SizedBox(width: 220, child: select);
  }
}

/// The device one view shows: what it is, how it came, and Remove… while
/// it can still connect. The computer Claktory runs on says what shows
/// under its entries instead.
class _DeviceCard extends StatelessWidget {
  const _DeviceCard({
    required this.device,
    required this.paired,
    required this.now,
    required this.onRemove,
  });

  final ActivityDevice device;

  /// It as Settings → Devices has it; null once removed.
  final PairedDevice? paired;
  final DateTime now;
  final ValueChanged<ActivityDevice> onRemove;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final phone = isPhoneLayout(context);
    final name = activityDeviceName(device.name);
    final String details;
    final String? note;
    if (device.thisComputer) {
      details = device.commands ? 'Commands' : 'App';
      note = device.commands
          ? 'Commands run on $name.'
          : "For now, a program on $name, yours or an agent's, can also "
                'show here as the app.';
    } else {
      final paired = this.paired;
      details = [
        activityDeviceKind(device),
        if (device.removedMs > 0)
          'removed ${pairedOn(device.removedMs.toInt(), now)}'
        else if (paired != null) ...[
          _lower(deviceAdded(paired, now)),
          if (paired.connected)
            'connected now'
          else if (paired.lastSeenMs > 0)
            'last connected ${formatAge(paired.lastSeenMs.toInt(), now)}',
        ],
      ].join(' · ');
      note = device.removedMs > 0
          ? null
          : 'It can still connect until you remove it.';
    }
    final removable =
        !device.thisComputer && device.removedMs == 0 && !approvesElsewhere;
    final card = Container(
      padding: const EdgeInsets.all(Space.m),
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(Radii.panel),
        border: Border.all(color: palette.hairline),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Container(
            width: 36,
            height: 36,
            decoration: BoxDecoration(
              color: palette.hover,
              borderRadius: BorderRadius.circular(Radii.control),
            ),
            alignment: Alignment.center,
            child: ExtensionGlyph(
              icon: _glyphOf(device),
              name: '',
              color: palette.textMuted,
            ),
          ),
          const SizedBox(width: Space.m),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: type.label.copyWith(
                    color: palette.text,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(height: 2),
                Text(
                  details,
                  style: type.caption.copyWith(color: palette.textMuted),
                ),
                if (note != null) ...[
                  const SizedBox(height: Space.xs),
                  Text(note, style: type.caption.copyWith(color: palette.text)),
                ],
              ],
            ),
          ),
          if (removable && !phone) ...[
            const SizedBox(width: Space.m),
            Button(
              label: 'Remove…',
              danger: true,
              filled: true,
              onPressed: () => onRemove(device),
            ),
          ],
        ],
      ),
    );
    if (!removable || !phone) return card;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        card,
        const SizedBox(height: Space.s),
        Button(
          label: 'Remove this device…',
          danger: true,
          onPressed: () => onRemove(device),
        ),
      ],
    );
  }
}

String _lower(String text) =>
    text.isEmpty ? text : '${text[0].toLowerCase()}${text.substring(1)}';

class _DayHeading extends StatelessWidget {
  const _DayHeading(this.day);

  final String day;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Container(
      padding: const EdgeInsets.only(top: Space.m, bottom: Space.xs),
      decoration: BoxDecoration(
        border: Border(bottom: BorderSide(color: palette.hairline)),
      ),
      child: Semantics(
        header: true,
        child: Text(
          day,
          style: TypeScale.of(context).caption
              .copyWith(color: palette.textMuted, fontWeight: FontWeight.w500),
        ),
      ),
    );
  }
}

/// [text] with each of [bold] in it, in order, as bold spans.
List<TextSpan> boldSpans(String text, List<String> bold, TextStyle strong) {
  final spans = <TextSpan>[];
  var at = 0;
  for (final name in bold) {
    if (name.isEmpty) continue;
    final found = text.indexOf(name, at);
    if (found < 0) continue;
    if (found > at) spans.add(TextSpan(text: text.substring(at, found)));
    spans.add(TextSpan(text: name, style: strong));
    at = found + name.length;
  }
  if (at < text.length) spans.add(TextSpan(text: text.substring(at)));
  return spans;
}

/// "14:31–14:36", on this device's clock.
String _range(BuildContext context, int from, int until) {
  final h24 = MediaQuery.maybeAlwaysUse24HourFormatOf(context) ?? true;
  final start = clockTime(from, h24: h24);
  return until <= 0 ? start : '$start–${clockTime(until, h24: h24)}';
}

String _clock(BuildContext context, int ms) => clockTime(
  ms,
  h24: MediaQuery.maybeAlwaysUse24HourFormatOf(context) ?? true,
);

/// A session's words: "Connected 14:02–15:20, directly", "Connected since
/// 14:02, through claktory.com"; from the app on the computer Claktory
/// runs on, "on Matt's Mac mini", named by [device].
String sessionLine(
  BuildContext context,
  DeviceSession session, {
  ActivityDevice? device,
}) {
  final from = session.fromMs.toInt();
  final until = session.untilMs.toInt();
  final when = until == 0
      ? 'since ${_clock(context, from)}'
      : _range(context, from, until);
  final path = switch (session.path) {
    SessionPath.SESSION_PATH_DIRECT => 'directly',
    SessionPath.SESSION_PATH_CLAKTORY => 'through claktory.com',
    SessionPath.SESSION_PATH_OTHER_RELAY => 'through another server',
    SessionPath.SESSION_PATH_THIS_COMPUTER =>
      'on ${device == null ? 'this computer' : activityDeviceName(device.name)}',
    _ => '',
  };
  return path.isEmpty ? 'Connected $when' : 'Connected $when, $path';
}

/// What a session opened: "Opened Bruno, June and Secrets"; past five,
/// "and 3 more"; "" for nothing.
String sessionOpened(DeviceSession session) {
  final names = [
    for (final opened in session.opened)
      if (opened.name.trim().isNotEmpty) activityName(opened.name),
  ];
  if (names.isEmpty) return '';
  if (names.length == 1) return 'Opened ${names.single}';
  if (names.length > 5) {
    return 'Opened ${names.take(5).join(', ')} and ${names.length - 5} more';
  }
  return 'Opened ${names.take(names.length - 1).join(', ')} and '
      '${names.last}';
}

/// One thing a device did: when, the line (names bold, "· not allowed"
/// when refused), what it was about, and the device, or, for an agent's
/// change, "Asked from" the device "via" the agents. A tap opens
/// where it happened, when it's still there.
class _ActionRow extends StatefulWidget {
  const _ActionRow({
    required this.row,
    required this.oneDevice,
    required this.device,
  });

  final DeviceActivityRow row;

  /// Only one device's rows show, so none names it.
  final bool oneDevice;
  final ActivityDevice? device;

  @override
  State<_ActionRow> createState() => _ActionRowState();
}

class _ActionRowState extends State<_ActionRow> {
  /// Why a tap found its place gone since ([whyGone]).
  String? _gone;

  Future<void> _open() async {
    final target = activityTarget(widget.row.place);
    if (target == null) return;
    final why = await whyGone(AppScope.of(context), target);
    if (!mounted) return;
    if (why != null) {
      setState(() => _gone = why);
      return;
    }
    openTarget(context, target);
  }

  @override
  Widget build(BuildContext context) {
    final row = widget.row;
    final oneDevice = widget.oneDevice;
    final device = widget.device;
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final opens =
        row.hasPlace() &&
        row.place.kind != ActivityPlaceKind.ACTIVITY_PLACE_KIND_UNSPECIFIED;
    final (text, bold) = activityLine(row);
    // A folded row, or repeats over more than a minute ("Changed settings
    // 3 times"): when it began, and its times after its line.
    final spans =
        row.folded ||
        (row.untilMs > row.atMs &&
            _clock(context, row.atMs.toInt()) !=
                _clock(context, row.untilMs.toInt()));
    final time = spans
        ? _range(context, row.atMs.toInt(), row.untilMs.toInt())
        : _clock(context, row.atMs.toInt());
    final outcome = switch (row.outcome) {
      ActivityOutcome.ACTIVITY_OUTCOME_NOT_ALLOWED => 'not allowed',
      ActivityOutcome.ACTIVITY_OUTCOME_FAILED => 'failed',
      _ => '',
    };
    final about = row.about.trim().isEmpty
        ? ''
        : visibleCodes(row.about.replaceAll(RegExp(r'\s+'), ' ').trim());
    final deviceName = activityDeviceName(
      row.deviceName.isEmpty ? device?.name ?? '' : row.deviceName,
    );
    final asked = row.asked
        ? [
            'Asked from ${deviceName.isEmpty ? 'a device' : deviceName}',
            if (row.via.isNotEmpty)
              'via ${row.via.map(activityDeviceName).join(', ')}',
          ].join(', ')
        : '';
    final label = [
      if (spans)
        [text, if (outcome.isNotEmpty) outcome].join(' ')
      else ...[
        time,
        [text, if (outcome.isNotEmpty) outcome].join(' '),
      ],
      if (spans)
        'from ${_clock(context, row.atMs.toInt())} '
            'to ${_clock(context, row.untilMs.toInt())}',
      if (about.isNotEmpty) about,
      if (asked.isNotEmpty)
        asked
      else if (!oneDevice && deviceName.isNotEmpty)
        'from $deviceName',
    ].join(', ');
    final strong = TextStyle(color: palette.text, fontWeight: FontWeight.w600);
    final stacked = largeText(context);
    final timeText = Text(
      spans ? _clock(context, row.atMs.toInt()) : time,
      style: type.body.copyWith(
        color: palette.textMuted,
        fontFeatures: const [FontFeature.tabularFigures()],
      ),
    );
    final words = Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text.rich(
          TextSpan(
            children: [
              ...boldSpans(text, bold, strong),
              if (spans) TextSpan(text: ' $time'),
              if (outcome.isNotEmpty)
                TextSpan(
                  text: ' · $outcome',
                  style: TextStyle(color: palette.danger),
                ),
            ],
          ),
          style: type.body.copyWith(color: palette.text),
        ),
        if (about.isNotEmpty)
          Text(
            '“$about”',
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: type.caption.copyWith(color: palette.textMuted),
          ),
        if (asked.isNotEmpty)
          _DeviceLine(device: device, name: asked)
        else if (!oneDevice && deviceName.isNotEmpty)
          _DeviceLine(device: device, name: deviceName),
        if (_gone case final gone?)
          Text(gone, style: type.caption.copyWith(color: palette.textFaint)),
      ],
    );
    return _Tappable(
      label: label,
      onTap: opens && _gone == null ? _open : null,
      child: stacked
          ? Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [timeText, words],
            )
          : Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                SizedBox(width: 58, child: timeText),
                Expanded(child: words),
              ],
            ),
    );
  }
}

/// The device's glyph and name, under a row.
class _DeviceLine extends StatelessWidget {
  const _DeviceLine({required this.device, required this.name});

  final ActivityDevice? device;
  final String name;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Padding(
      padding: const EdgeInsets.only(top: 2),
      child: Row(
        children: [
          ExtensionGlyph(
            icon: _glyphOf(device),
            name: '',
            color: palette.textFaint,
            size: 12,
          ),
          const SizedBox(width: Space.xs),
          Flexible(
            child: Text(
              name,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TypeScale.of(context).caption
                  .copyWith(color: palette.textFaint),
            ),
          ),
        ],
      ),
    );
  }
}

/// A connection: as a row among every device's, or one device's separator
/// over what it did in it.
class _SessionRow extends StatelessWidget {
  const _SessionRow({
    required this.session,
    required this.separator,
    required this.device,
  });

  final DeviceSession session;
  final bool separator;
  final ActivityDevice? device;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final line = sessionLine(context, session, device: device);
    final opened = sessionOpened(session);
    if (separator) {
      return Semantics(
        container: true,
        label: [line, if (opened.isNotEmpty) opened].join(', '),
        excludeSemantics: true,
        child: Container(
          margin: const EdgeInsets.only(top: Space.s),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.m,
            vertical: Space.s,
          ),
          decoration: BoxDecoration(
            color: palette.hover,
            border: Border(
              left: BorderSide(color: palette.textFaint, width: 2),
            ),
          ),
          child: Text.rich(
            TextSpan(
              children: [
                TextSpan(
                  text: line,
                  style: TextStyle(
                    color: palette.text,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                if (opened.isNotEmpty) TextSpan(text: ' · $opened'),
              ],
            ),
            style: type.caption.copyWith(color: palette.textMuted),
          ),
        ),
      );
    }
    final name = activityDeviceName(device?.name ?? '');
    return _Tappable(
      label: [
        _clock(context, session.fromMs.toInt()),
        line,
        if (opened.isNotEmpty) opened,
        if (name.isNotEmpty) 'from $name',
      ].join(', '),
      onTap: null,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(
            width: 58,
            child: Text(
              _clock(context, session.fromMs.toInt()),
              style: type.body.copyWith(color: palette.textMuted),
            ),
          ),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(line, style: type.body.copyWith(color: palette.textMuted)),
                if (opened.isNotEmpty)
                  Text(
                    opened,
                    style: type.caption.copyWith(color: palette.textMuted),
                  ),
                if (name.isNotEmpty) _DeviceLine(device: device, name: name),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

/// A row under a hairline, read as one: a button with a chevron when it
/// opens something, with the hover's fill.
class _Tappable extends StatelessWidget {
  const _Tappable({
    required this.label,
    required this.onTap,
    required this.child,
  });

  final String label;
  final VoidCallback? onTap;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Semantics(
      container: true,
      button: onTap != null,
      label: label,
      excludeSemantics: true,
      onTap: onTap,
      child: Pressable(
        onTap: onTap,
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(minHeight: Metrics.of(context).target),
          padding: const EdgeInsets.symmetric(vertical: Space.s),
          decoration: BoxDecoration(
            color: hovered && onTap != null ? palette.hover : null,
            border: Border(bottom: BorderSide(color: palette.hairline)),
          ),
          child: Row(
            children: [
              Expanded(child: child),
              if (onTap != null) ...[
                const SizedBox(width: Space.s),
                Chevron(color: palette.textFaint, down: false),
                const SizedBox(width: Space.xs),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

/// Where [place] opens, or null for nowhere.
OpenTarget? activityTarget(ActivityPlace place) {
  final id = place.id;
  return switch (place.kind) {
    ActivityPlaceKind.ACTIVITY_PLACE_KIND_CONVERSATION => OpenEntry(
      id,
      place.seq.toInt(),
    ),
    ActivityPlaceKind.ACTIVITY_PLACE_KIND_CHAT => OpenChat(id),
    ActivityPlaceKind.ACTIVITY_PLACE_KIND_AGENT_SETTINGS => OpenAgentSettings(
      id,
    ),
    ActivityPlaceKind.ACTIVITY_PLACE_KIND_SECRET => OpenSecret(id),
    ActivityPlaceKind.ACTIVITY_PLACE_KIND_DEVICE => OpenDevice(id),
    ActivityPlaceKind.ACTIVITY_PLACE_KIND_SETTINGS => OpenSettings(id),
    ActivityPlaceKind.ACTIVITY_PLACE_KIND_PIPE => OpenPipe(id),
    ActivityPlaceKind.ACTIVITY_PLACE_KIND_PROJECT => OpenProject(id),
    ActivityPlaceKind.ACTIVITY_PLACE_KIND_FILE => OpenFile(id),
    ActivityPlaceKind.ACTIVITY_PLACE_KIND_APP => OpenApp(id),
    _ => null,
  };
}
