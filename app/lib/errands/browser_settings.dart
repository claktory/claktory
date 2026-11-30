import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../backend.dart';
import '../characters/character.dart';
import '../claktory_identity.dart' show claktoryName;
import '../controls.dart';
import '../devices.dart' show QuietLink;
import '../extensions.dart' show logTime;
import '../forms.dart' show FormFrame;
import '../identity.dart';
import '../markdown.dart' show CodeBlock;
import '../message_time.dart' show clockTime;
import '../mobile/lines.dart';
import '../mobile/metrics.dart' show TypeScale;
import '../notification_settings.dart' show NotificationSwitch, minutesOfDay;
import '../mobile/presentation.dart' show SheetAction, showActions;
import '../protocol/factory/v1/factory.pb.dart';
import '../scope.dart';
import '../settings_shell.dart' show SettingAnchor;
import '../tell_rivet.dart' show ErrorLine;
import 'browser_agent.dart';
import 'browser_session.dart';
import 'mac_browser.dart' show MacBrowserSection;
import 'origin.dart';
import 'signup_email.dart';
import 'tab_screens.dart' show watchBrowser;

/// Why the browser can't run on this computer, and what sets it up: the
/// command, whole and in monospace with Copy, or the NixOS lines.
class AgentBrowserSetupView extends StatelessWidget {
  const AgentBrowserSetupView({
    super.key,
    required this.setup,
    this.problem = true,
  });

  final AgentBrowserSetup setup;

  final bool problem;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (problem)
          Text(
            setup.problem.isEmpty
                ? "Claktory's browser can't run on this computer."
                : setup.problem,
            style: type.body.copyWith(color: palette.text),
          ),
        if (!setup.unsupported && setup.command.isNotEmpty) ...[
          if (problem) const SizedBox(height: Space.s),
          Text(
            // Linux's runs through sudo; a Mac's (brew, container) doesn't.
            setup.command.contains('sudo ')
                ? 'Run this once in a terminal on this computer. It asks for '
                      "your administrator's password."
                : 'Run this once in a terminal on this computer.',
            style: type.caption.copyWith(color: palette.textMuted),
          ),
          const SizedBox(height: Space.xs),
          _Copyable(setup.command),
        ],
        if (!setup.unsupported && setup.nixosLines.isNotEmpty) ...[
          const SizedBox(height: Space.s),
          Text(
            'On NixOS, add these lines to your configuration, then rebuild.',
            style: type.caption.copyWith(color: palette.textMuted),
          ),
          const SizedBox(height: Space.xs),
          _Copyable(setup.nixosLines),
        ],
      ],
    );
  }
}

/// A command to run in a terminal, with Copy: Settings → Security's steps
/// show theirs the same way.
typedef CopyableCommand = _Copyable;

class _Copyable extends StatefulWidget {
  const _Copyable(this.text);

  final String text;

  @override
  State<_Copyable> createState() => _CopyableState();
}

class _CopyableState extends State<_Copyable> {
  var _copied = false;

  @override
  Widget build(BuildContext context) => ActionLine(
    lead: CodeBlock(widget.text, copy: false),
    action: Button(
      label: _copied ? 'Copied' : 'Copy',
      onPressed: () {
        unawaited(Clipboard.setData(ClipboardData(text: widget.text)));
        setState(() => _copied = true);
      },
    ),
  );
}

class AgentBrowserSettings extends StatelessWidget {
  const AgentBrowserSettings({super.key, required this.workspace});

  final Workspace workspace;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final browser = workspace.agentBrowser;
    final agents = [
      for (final agent in workspace.agents)
        if (hasBrowser(agent)) agent,
    ];
    Widget heading(String text) => Padding(
      padding: const EdgeInsets.only(top: Space.l, bottom: Space.xs),
      child: Text(
        text,
        style: type.caption.copyWith(
          color: palette.textMuted,
          fontWeight: FontWeight.w600,
        ),
      ),
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _Status(browser: browser),
        if (workspace.hasMacBrowser())
          MacBrowserSection(mac: workspace.macBrowser),
        SettingAnchor(
          id: 'agent-browsers',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              heading("Agents' browsers"),
              if (agents.isEmpty)
                Text(
                  'No agent has the browser yet. Ask Rivet to give it to '
                  "one, or turn on Browser in an agent's settings.",
                  style: type.body.copyWith(color: palette.textMuted),
                )
              else
                for (final agent in agents)
                  AgentBrowserRow(key: ValueKey(agent.id), agent: agent),
            ],
          ),
        ),
        SettingAnchor(
          id: signupEmailAnchor,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              heading('Email for sign-ups'),
              SignupEmail(workspace: workspace),
            ],
          ),
        ),
        SettingAnchor(
          id: 'browser-hours',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              heading('Browser hours'),
              _Hours(browser: browser),
            ],
          ),
        ),
        SettingAnchor(
          id: 'browser-locale',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              heading('Time zone and languages'),
              _Locale(browser: browser),
            ],
          ),
        ),
        SettingAnchor(
          id: 'agent-browser-log',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              heading('Browser log'),
              ActionLine(
                lead: Text(
                  'What agents did in their browsers',
                  style: type.body.copyWith(color: palette.text),
                ),
                action: Button(
                  label: 'Open',
                  onPressed: () => showModal(
                    context,
                    (context, close) => BrowserLog(close: close),
                  ),
                ),
              ),
            ],
          ),
        ),
      ],
    );
  }
}

class _Status extends StatefulWidget {
  const _Status({required this.browser});

  final AgentBrowser browser;

  @override
  State<_Status> createState() => _StatusState();
}

class _StatusState extends State<_Status> {
  var _unfolded = false;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final browser = widget.browser;
    final setup = browser.setup;
    if (browser.state == AgentBrowserState.AGENT_BROWSER_STATE_UNAVAILABLE) {
      if (setup.unsupported) {
        final name = claktoryName(AppScope.of(context));
        return Text(
          setup.problem.isEmpty
              ? "$name can't run it. It needs a Mac with Apple silicon and "
                    'macOS 26 or later.'
              : "$name can't run it. ${setup.problem}",
          style: type.body.copyWith(color: palette.text),
        );
      }
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            'Not set up yet. An agent sets it up the first time it needs it.',
            style: type.body.copyWith(color: palette.text),
          ),
          if (setup.command.isNotEmpty || setup.nixosLines.isNotEmpty) ...[
            const SizedBox(height: Space.xs),
            Align(
              alignment: AlignmentDirectional.centerStart,
              child: QuietLink(
                label: _unfolded ? 'Hide' : 'Set it up yourself',
                onTap: () => setState(() => _unfolded = !_unfolded),
              ),
            ),
            if (_unfolded) ...[
              const SizedBox(height: Space.s),
              AgentBrowserSetupView(setup: setup, problem: false),
            ],
          ],
        ],
      );
    }
    // Some Claktories send Chrome's product with it ("Chrome/158…").
    final version = browser.chromeVersion
        .replaceFirst(RegExp(r'^[A-Za-z]+/'), '')
        .split('.')
        .first;
    return Row(
      children: [
        Dot(
          color: browser.state == AgentBrowserState.AGENT_BROWSER_STATE_OFF
              ? palette.textFaint
              : palette.signal,
        ),
        const SizedBox(width: Space.s),
        Expanded(
          child: Text.rich(
            TextSpan(
              children: [
                TextSpan(
                  text: 'Ready',
                  style: type.body.copyWith(
                    color: palette.text,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                if (version.isNotEmpty)
                  TextSpan(
                    text: ' · Chrome $version',
                    style: type.body.copyWith(color: palette.textMuted),
                  ),
              ],
            ),
          ),
        ),
      ],
    );
  }
}

class AgentBrowserRow extends StatefulWidget {
  const AgentBrowserRow({super.key, required this.agent});

  final Agent agent;

  @override
  State<AgentBrowserRow> createState() => _AgentBrowserRowState();
}

class _AgentBrowserRowState extends State<AgentBrowserRow> {
  String? _error;
  var _busy = false;

  Future<void> _run(Future<void> Function() request) async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await request();
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
    }
    if (mounted) setState(() => _busy = false);
  }

  Future<void> _actions(BuildContext context) async {
    final backend = AppScope.of(context);
    final agent = widget.agent;
    final workspace = backend.workspace.workspace;
    final session = AgentBrowserSession.of(backend);
    // "www.x.com" and "x.com" read as one site, so signing out clears both.
    final sites = <String, List<String>>{};
    for (final origin
        in browserOf(workspace, agent.id)?.signedInSites ?? const <String>[]) {
      (sites[siteName(origin)] ??= []).add(origin);
    }
    final action = await showActions<String>(
      context,
      title: agent.name,
      actions: [
        for (final host in sites.keys)
          SheetAction('Sign out of $host', 'site:$host'),
        const SheetAction('Browser hours…', 'hours'),
        const SheetAction('Delete browser data…', 'delete'),
        const SheetAction('Turn off browser…', 'off', destructive: true),
      ],
    );
    if (!context.mounted || action == null) return;
    if (action.startsWith('site:')) {
      final origins = sites[action.substring(5)] ?? const [];
      await _run(() async {
        for (final origin in origins) {
          await session.signOut(agentId: agent.id, site: origin);
        }
      });
    } else if (action == 'hours') {
      await showModal(
        context,
        (context, close) => AgentBrowserHoursForm(
          agent: agent,
          browser: browserOf(workspace, agent.id),
          defaults: workspace.agentBrowser,
          close: close,
        ),
      );
    } else if (action == 'delete') {
      final sure = await showActions<bool>(
        context,
        title: "Delete ${agent.name}'s browser data?",
        message:
            '${agent.name} is signed out of every site, and the browser’s '
            'data is deleted. Your logins stay in Secrets.',
        actions: const [SheetAction('Delete', true, destructive: true)],
      );
      if (sure != true || !mounted) return;
      await _run(() => session.deleteData(agentId: agent.id));
    } else if (action == 'off') {
      await _run(() => turnOffBrowser(context, backend, agent));
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final backend = AppScope.of(context);
    final agent = widget.agent;
    final hosts = signedInHosts(backend.workspace.workspace, agent.id);
    final browser = browserOf(backend.workspace.workspace, agent.id);
    final h24 = MediaQuery.maybeAlwaysUse24HourFormatOf(context) ?? true;
    final own = browser != null && browser.ownHours
        ? 'Own hours: ${hoursRange(browser, h24: h24)}'
        : null;
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.s),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              ExcludeSemantics(child: AgentCharacter(agent: agent, size: 28)),
              const SizedBox(width: Space.s),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      agent.name,
                      style: type.body.copyWith(
                        color: palette.text,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    Text(
                      signedInText(hosts),
                      style: type.caption.copyWith(color: palette.textMuted),
                    ),
                    LookOnlyLine(
                      of: () =>
                          browserOf(backend.workspace.workspace, agent.id),
                      style: type.caption.copyWith(color: palette.textMuted),
                    ),
                    if (own != null)
                      Text(
                        own,
                        style: type.caption.copyWith(color: palette.textMuted),
                      ),
                  ],
                ),
              ),
              const SizedBox(width: Space.s),
              // Only while it's open: there's nothing to watch otherwise.
              if (browserOpen(backend.workspace.workspace, agent.id)) ...[
                Button(
                  label: 'Watch',
                  onPressed: () => watchBrowser(context, agent),
                ),
                const SizedBox(width: Space.xs),
              ],
              Builder(
                builder: (context) => GlyphButton(
                  label: "${agent.name}'s browser",
                  active: false,
                  onTap: () {
                    if (!_busy) unawaited(_actions(context));
                  },
                  glyph: (color) => ExtensionGlyph(
                    icon: 'ellipsis',
                    name: 'More',
                    color: color,
                  ),
                ),
              ),
            ],
          ),
          if (_error case final error?)
            ErrorLine(error, about: "Couldn't change ${agent.name}'s browser"),
        ],
      ),
    );
  }
}

/// [minute] after midnight as a clock reads it ("07:00", "7:00 AM"), its
/// start and end "midnight".
String hoursClock(int minute, {bool h24 = true}) =>
    minute % 1440 == 0 ? 'midnight' : minutesOfDay(minute, h24: h24);

/// When [browser]'s hours let agents act: "from 07:00 until midnight", or
/// "at any time" without hours.
String hoursText(AgentBrowser browser, {bool h24 = true}) => browser.hasHours()
    ? 'from ${hoursClock(browser.hours.fromMinute, h24: h24)} until '
          '${hoursClock(browser.hours.untilMinute, h24: h24)}'
    : 'at any time';

/// [browser]'s hours as a range: "07:00–midnight", or "any time" without
/// hours.
String hoursRange(AgentBrowser browser, {bool h24 = true}) => browser.hasHours()
    ? '${hoursClock(browser.hours.fromMinute, h24: h24)}–'
          '${hoursClock(browser.hours.untilMinute, h24: h24)}'
    : 'any time';

/// An agent's browser outside its hours, when it can act again: "Can only
/// look until 07:00". In [zone], the time zone the hours are in (Claktory's
/// browser's), named as the hours' note names it, when [deviceZone], this
/// device's, is known to be another; else on this device's clock. Null while
/// it can act.
String? lookOnlyLine(
  AgentBrowser? browser, {
  bool h24 = true,
  String zone = '',
  String? deviceZone,
}) {
  if (browser == null || !browser.lookOnly) return null;
  final until = browser.hoursChangeMs.toInt();
  if (until <= 0) return 'Can only look';
  if (browser.hasHours() &&
      zone.isNotEmpty &&
      deviceZone != null &&
      zone != deviceZone) {
    return 'Can only look until '
        '${hoursClock(browser.hours.fromMinute, h24: h24)}, in '
        '${zone.replaceAll('_', ' ')} time';
  }
  final at = DateTime.fromMillisecondsSinceEpoch(until);
  return 'Can only look until '
      '${at.hour == 0 && at.minute == 0 ? 'midnight' : clockTime(until, h24: h24)}';
}

/// [lookOnlyLine] for the browser [of] gives, with this device's time
/// zone; nothing while it can act.
class LookOnlyLine extends StatefulWidget {
  const LookOnlyLine({
    super.key,
    required this.of,
    required this.style,
    this.textKey,
    this.padding = EdgeInsets.zero,
  });

  final AgentBrowser? Function() of;
  final TextStyle style;

  /// Around the line, while it shows.
  final EdgeInsets padding;

  /// The line's own key, while it shows.
  final Key? textKey;

  @override
  State<LookOnlyLine> createState() => _LookOnlyLineState();
}

class _LookOnlyLineState extends State<LookOnlyLine> {
  String? _deviceZone;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    unawaited(_ask());
  }

  Future<void> _ask() async {
    final zone = await AgentBrowserSession.of(AppScope.of(context)).timeZone();
    if (mounted && zone != _deviceZone) setState(() => _deviceZone = zone);
  }

  @override
  Widget build(BuildContext context) {
    final store = AppScope.of(context).workspace;
    return ListenableBuilder(
      listenable: store,
      builder: (context, _) {
        final line = lookOnlyLine(
          widget.of(),
          h24: MediaQuery.maybeAlwaysUse24HourFormatOf(context) ?? true,
          zone: store.workspace.agentBrowser.timeZone,
          deviceZone: _deviceZone,
        );
        return line == null
            ? const SizedBox.shrink()
            : Padding(
                padding: widget.padding,
                child: Text(line, key: widget.textKey, style: widget.style),
              );
      },
    );
  }
}

/// What browser hours' times are in: the browser's time zone, named when
/// it isn't [deviceZone], this device's.
String hoursZoneNote(AgentBrowser browser, String? deviceZone) {
  if (browser.timeZone.isEmpty) {
    return ', in the time zone of the computer Claktory runs on';
  }
  if (browser.timeZone == deviceZone) return '';
  return ', in ${browser.timeZone.replaceAll('_', ' ')} time';
}

/// The hours agents start with when the person turns them on.
final _usualHours = BrowserHours(fromMinute: 7 * 60, untilMinute: 24 * 60);

/// The default browser hours: any time, or from and until, each change
/// sent at once; the Workspace that follows shows it.
class _Hours extends StatefulWidget {
  const _Hours({required this.browser});

  final AgentBrowser browser;

  @override
  State<_Hours> createState() => _HoursState();
}

class _HoursState extends State<_Hours> {
  String? _deviceZone;
  String? _error;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    unawaited(_ask());
  }

  Future<void> _ask() async {
    final zone = await AgentBrowserSession.of(AppScope.of(context)).timeZone();
    if (mounted && zone != _deviceZone) setState(() => _deviceZone = zone);
  }

  Future<void> _set(BrowserHours? hours) async {
    setState(() => _error = null);
    try {
      await AgentBrowserSession.of(AppScope.of(context)).setHours(hours: hours);
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
    }
  }

  @override
  Widget build(BuildContext context) {
    final browser = widget.browser;
    final h24 = MediaQuery.maybeAlwaysUse24HourFormatOf(context) ?? true;
    final hours = browser.hours;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        NotificationSwitch(
          label: 'Only at set hours',
          note: browser.hasHours()
              ? 'Agents can act ${hoursText(browser, h24: h24)}'
                    '${hoursZoneNote(browser, _deviceZone)}. Outside these '
                    "hours they can only look at what's open."
              : 'Agents can act at any time.',
          value: browser.hasHours(),
          onChanged: (on) => unawaited(_set(on ? _usualHours : null)),
        ),
        if (browser.hasHours()) ...[
          LookOnlyLine(
            of: () => AppScope.of(context).workspace.workspace.agentBrowser,
            textKey: const ValueKey('browser-hours-look-only'),
            padding: const EdgeInsets.only(left: Space.xl, top: Space.xs),
            style: TypeScale.of(context).caption
                .copyWith(color: Palette.of(context).textMuted),
          ),
          const SizedBox(height: Space.s),
          Padding(
            padding: const EdgeInsets.only(left: Space.xl),
            child: BrowserHoursTimes(
              from: hours.fromMinute,
              until: hours.untilMinute,
              onChanged: (from, until) => unawaited(
                _set(BrowserHours(fromMinute: from, untilMinute: until)),
              ),
            ),
          ),
        ],
        if (_error case final error?)
          ErrorLine(error, about: "Couldn't change the browser hours"),
      ],
    );
  }
}

/// Browser hours' From and Until, each a choice of half hours (the time
/// set added when it isn't one); never the other's time, since the hours
/// can't start and end at once.
class BrowserHoursTimes extends StatelessWidget {
  const BrowserHoursTimes({
    super.key,
    required this.from,
    required this.until,
    required this.onChanged,
  });

  final int from;
  final int until;
  final void Function(int from, int until) onChanged;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final h24 = MediaQuery.maybeAlwaysUse24HourFormatOf(context) ?? true;
    final phone = isPhoneLayout(context);
    final labelStyle = TypeScale.of(context).body
        .copyWith(color: palette.textMuted);
    // Both labels as wide as the wider, so the boxes line up when Until
    // goes under From (a phone), at any text size.
    double wide(String label) {
      final painter = TextPainter(
        text: TextSpan(text: label, style: labelStyle),
        textDirection: Directionality.of(context),
        textScaler: MediaQuery.textScalerOf(context),
        maxLines: 1,
      )..layout();
      final width = painter.width;
      painter.dispose();
      return width;
    }

    final labelWidth = math.max(
      40.0,
      math.max(wide('From'), wide('Until')).ceilToDouble(),
    );
    Widget pick(
      String label,
      int value,
      List<int> times,
      ValueChanged<int> onPicked,
    ) => Wrap(
      spacing: Space.s,
      runSpacing: Space.xs,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: [
        SizedBox(
          width: labelWidth,
          child: Text(label, style: labelStyle),
        ),
        SizedBox(
          width: phone ? 160 : 120,
          child: Select(
            title: label,
            value: value,
            options: [
              for (final minute in {value, ...times}.toList()..sort())
                SelectOption(minute, hoursClock(minute, h24: h24)),
            ],
            onChanged: (minute) {
              if (minute != value) onPicked(minute);
            },
          ),
        ),
      ],
    );
    return Wrap(
      spacing: Space.l,
      runSpacing: Space.s,
      children: [
        pick('From', from, [
          for (var minute = 0; minute < 1440; minute += 30)
            if (minute != until % 1440) minute,
        ], (picked) => onChanged(picked, until)),
        pick('Until', until, [
          for (var minute = 30; minute <= 1440; minute += 30)
            if (minute % 1440 != from % 1440) minute,
        ], (picked) => onChanged(from, picked)),
      ],
    );
  }
}

/// How an agent's browser hours are set: as the default, its own, or any
/// time.
enum _HoursChoice { usual, own, anyTime }

/// One agent's browser hours: the same as the default, its own from and
/// until, or any time.
class AgentBrowserHoursForm extends StatefulWidget {
  const AgentBrowserHoursForm({
    super.key,
    required this.agent,
    required this.browser,
    required this.defaults,
    required this.close,
  });

  final Agent agent;

  /// Its browser's entry, with the hours in effect for it; null before it
  /// has one, on the default.
  final AgentBrowser? browser;

  /// The machine-wide browser, with the default hours.
  final AgentBrowser defaults;
  final VoidCallback close;

  @override
  State<AgentBrowserHoursForm> createState() => _AgentBrowserHoursFormState();
}

class _AgentBrowserHoursFormState extends State<AgentBrowserHoursForm> {
  late var _choice = switch (widget.browser) {
    final browser? when browser.ownHours =>
      browser.hasHours() ? _HoursChoice.own : _HoursChoice.anyTime,
    _ => _HoursChoice.usual,
  };
  late var _from = _start.fromMinute;
  late var _until = _start.untilMinute;
  var _saving = false;
  String? _error;

  /// The hours the times start at: its own, the default's, or the usual.
  BrowserHours get _start => switch (widget.browser) {
    final browser? when browser.ownHours && browser.hasHours() => browser.hours,
    _ when widget.defaults.hasHours() => widget.defaults.hours,
    _ => _usualHours,
  };

  Future<void> _save() async {
    if (_saving) return;
    setState(() {
      _saving = true;
      _error = null;
    });
    final session = AgentBrowserSession.of(AppScope.of(context));
    final id = widget.agent.id;
    try {
      await switch (_choice) {
        _HoursChoice.usual => session.setHours(agentId: id, useDefault: true),
        _HoursChoice.anyTime => session.setHours(agentId: id),
        _HoursChoice.own => session.setHours(
          agentId: id,
          hours: BrowserHours(fromMinute: _from, untilMinute: _until),
        ),
      };
      widget.close();
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _saving = false;
          _error = failure.message;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final name = widget.agent.name;
    final h24 = MediaQuery.maybeAlwaysUse24HourFormatOf(context) ?? true;
    return FormFrame(
      title: "$name's browser hours",
      body: "Outside these hours, $name can only look at what's open.",
      error: _error,
      submitLabel: 'Save',
      onSubmit: _saving ? null : _save,
      onCancel: widget.close,
      fields: [
        Field(
          label: 'Can act',
          child: Select<_HoursChoice>(
            title: 'Can act',
            value: _choice,
            options: [
              SelectOption(
                _HoursChoice.usual,
                'Default (${hoursRange(widget.defaults, h24: h24)})',
              ),
              const SelectOption(_HoursChoice.own, 'At set hours'),
              const SelectOption(_HoursChoice.anyTime, 'At any time'),
            ],
            onChanged: (choice) => setState(() => _choice = choice),
          ),
        ),
        if (_choice == _HoursChoice.own)
          BrowserHoursTimes(
            from: _from,
            until: _until,
            onChanged: (from, until) => setState(() {
              _from = from;
              _until = until;
            }),
          ),
      ],
    );
  }
}

class _Locale extends StatefulWidget {
  const _Locale({required this.browser});

  final AgentBrowser browser;

  @override
  State<_Locale> createState() => _LocaleState();
}

class _LocaleState extends State<_Locale> {
  String? _deviceZone;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    unawaited(_ask());
  }

  Future<void> _ask() async {
    final zone = await AgentBrowserSession.of(AppScope.of(context)).timeZone();
    if (mounted && zone != _deviceZone) setState(() => _deviceZone = zone);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final browser = widget.browser;
    final session = AgentBrowserSession.of(AppScope.of(context));
    final languages = browser.languages.isEmpty
        ? const ['en-US']
        : browser.languages.toList();
    final device =
        browser.timeZone.isNotEmpty &&
        browser.timeZone == _deviceZone &&
        _sameList(languages, session.languages());
    final words = [
      browser.timeZone.isEmpty ? "This computer's time zone" : browser.timeZone,
      languages.join(', '),
    ].join(' · ');
    return ActionLine(
      lead: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            device ? "This device's: $words" : words,
            style: type.body.copyWith(color: palette.text),
          ),
          Text(
            device
                ? 'Sites see these. They match this device, so the browser '
                      'looks like yours.'
                : 'Sites see these.',
            style: type.caption.copyWith(color: palette.textMuted),
          ),
        ],
      ),
      action: Button(
        label: 'Change…',
        onPressed: () => showModal(
          context,
          (context, close) =>
              AgentBrowserLocaleForm(browser: browser, close: close),
        ),
      ),
    );
  }
}

bool _sameList(List<String> a, List<String> b) =>
    a.length == b.length &&
    [for (var i = 0; i < a.length; i++) a[i] == b[i]].every((same) => same);

class BrowserLog extends StatefulWidget {
  const BrowserLog({super.key, required this.close});

  final VoidCallback close;

  @override
  State<BrowserLog> createState() => _BrowserLogState();
}

class _BrowserLogState extends State<BrowserLog> {
  var _agentId = '';
  ErrandLog? _log;
  String? _error;
  var _asked = 0;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_asked == 0) unawaited(_load());
  }

  Future<void> _load() async {
    final asked = ++_asked;
    final agentId = _agentId;
    try {
      final log = await AppScope.of(context).listErrandLog(agentId: agentId);
      if (mounted && asked == _asked) {
        setState(() {
          _log = log;
          _error = null;
        });
      }
    } on RequestFailure catch (failure) {
      if (mounted && asked == _asked) setState(() => _error = failure.message);
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final store = AppScope.of(context).workspace;
    final workspace = store.workspace;
    final agents = [
      for (final agent in workspace.agents)
        if (hasBrowser(agent) || agent.id == _agentId) agent,
    ];
    return FormFrame(
      title: 'Browser log',
      body: 'What agents did in their browsers in the last 7 days.',
      error: null,
      submitLabel: 'Done',
      onSubmit: widget.close,
      onCancel: widget.close,
      fields: [
        if (agents.isNotEmpty)
          Padding(
            padding: const EdgeInsets.only(bottom: Space.m),
            child: Align(
              alignment: AlignmentDirectional.centerStart,
              child: SizedBox(
                width: 220,
                child: Select<String>(
                  title: 'Agent',
                  value: _agentId,
                  options: [
                    const SelectOption('', 'All agents'),
                    for (final agent in agents)
                      SelectOption(agent.id, agent.name),
                  ],
                  onChanged: (id) {
                    setState(() {
                      _agentId = id;
                      _log = null;
                    });
                    unawaited(_load());
                  },
                ),
              ),
            ),
          ),
        if (_error case final error?)
          ErrorLine(error, about: "Claktory couldn't show the browser log.")
        else if (_log case final log?)
          if (log.entries.isEmpty)
            Text(
              'Nothing done yet.',
              style: type.body.copyWith(color: palette.textMuted),
            )
          else
            for (final entry in log.entries.reversed)
              _LogRow(entry: entry, agent: store.agent(entry.agentId)),
      ],
    );
  }
}

/// One thing done: when, who, what, where; the element it was done to as
/// the page's words, in quotes.
class _LogRow extends StatelessWidget {
  const _LogRow({required this.entry, required this.agent});

  final ErrandLogEntry entry;
  final Agent? agent;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final who = entry.agentId.isEmpty ? 'You' : (agent?.name ?? 'An agent');
    final where = [
      if (entry.origin.isNotEmpty) originHost(entry.origin),
      entry.path,
    ].join();
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.s),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text.rich(
            TextSpan(
              children: [
                TextSpan(
                  text: '$who: ${entry.action}',
                  style: type.body.copyWith(color: palette.text),
                ),
                if (entry.target.isNotEmpty)
                  TextSpan(
                    text: ' “${entry.target}”',
                    style: type.body.copyWith(color: palette.textMuted),
                  ),
              ],
            ),
          ),
          Text(
            [
              logTime(DateTime.fromMillisecondsSinceEpoch(entry.atMs.toInt())),
              if (where.isNotEmpty) where,
              if (entry.outcome.isNotEmpty) entry.outcome,
            ].join(' · '),
            style: type.caption.copyWith(
              color: entry.outcome.isEmpty ? palette.textFaint : palette.danger,
            ),
          ),
        ],
      ),
    );
  }
}

/// Claktory's browser's time zone and languages, set together: a time zone
/// typed or picked from the backend's list, and languages most preferred
/// first. Empty is not set: the computer's zone, en-US.
class AgentBrowserLocaleForm extends StatefulWidget {
  const AgentBrowserLocaleForm({
    super.key,
    required this.browser,
    required this.close,
    this.listTimeZones,
  });

  final AgentBrowser browser;
  final VoidCallback close;

  /// In tests, where the zones come from instead of the backend.
  @visibleForTesting
  final Future<List<String>> Function()? listTimeZones;

  @override
  State<AgentBrowserLocaleForm> createState() => _AgentBrowserLocaleFormState();
}

class _AgentBrowserLocaleFormState extends State<AgentBrowserLocaleForm> {
  late final _zone = TextEditingController(text: widget.browser.timeZone);
  final _zoneFocus = FocusNode(debugLabel: 'time zone');
  late final _languages = widget.browser.languages.toList();
  final _add = TextEditingController();
  List<String> _zones = const [];
  var _saving = false;
  String? _error;

  /// How many matching zones show under the field.
  static const _shown = 5;

  @override
  void initState() {
    super.initState();
    _zone.addListener(_changed);
    _zoneFocus.addListener(_changed);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_zones.isEmpty) unawaited(_loadZones());
  }

  Future<void> _loadZones() async {
    try {
      final zones =
          await (widget.listTimeZones ?? AppScope.of(context).listTimeZones)();
      if (mounted) setState(() => _zones = zones);
    } on RequestFailure {
      // Typing a zone still works; the backend checks it on Save.
    }
  }

  void _changed() => setState(() {});

  @override
  void dispose() {
    _zone.dispose();
    _zoneFocus.dispose();
    _add.dispose();
    super.dispose();
  }

  /// The zones matching what's typed: every word in the name, spaces as
  /// underscores ("new york" finds America/New_York).
  List<String> get _matches {
    final typed = _zone.text.trim().toLowerCase();
    if (typed.isEmpty) return const [];
    final words = typed.split(RegExp(r'\s+'));
    return [
      for (final zone in _zones)
        if (zone.toLowerCase() != typed &&
            words.every(
              (word) =>
                  zone.toLowerCase().replaceAll('_', ' ').contains(word) ||
                  zone.toLowerCase().contains(word),
            ))
          zone,
    ].take(_shown).toList();
  }

  void _addLanguage() {
    final tag = _add.text.trim();
    if (tag.isEmpty) return;
    setState(() {
      if (!_languages.contains(tag)) _languages.add(tag);
      _add.clear();
    });
  }

  void _move(int from, int by) => setState(() {
    final tag = _languages.removeAt(from);
    _languages.insert(from + by, tag);
  });

  /// This device's zone and languages, in place of what's there.
  Future<void> _useDevice() async {
    final session = AgentBrowserSession.of(AppScope.of(context));
    final zone = await session.timeZone();
    if (!mounted) return;
    setState(() {
      if (zone != null) _zone.text = zone;
      _languages
        ..clear()
        ..addAll(session.languages());
    });
  }

  Future<void> _save() async {
    if (_saving) return;
    _addLanguage();
    setState(() {
      _saving = true;
      _error = null;
    });
    try {
      await AgentBrowserSession.of(AppScope.of(context))
          .setLocale(_zone.text.trim(), _languages);
      widget.close();
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _saving = false;
          _error = failure.message;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final matches = _zoneFocus.hasFocus ? _matches : const <String>[];
    return FormFrame(
      title: 'Time zone and languages',
      body:
          "What sites see in Claktory's browser. A change applies the next "
          'time it starts.',
      error: _error,
      submitLabel: 'Save',
      onSubmit: _saving ? null : _save,
      onCancel: widget.close,
      fields: [
        Padding(
          padding: const EdgeInsets.only(bottom: Space.l),
          child: Align(
            alignment: AlignmentDirectional.centerStart,
            child: Button(label: "Use this device's", onPressed: _useDevice),
          ),
        ),
        Field(
          label: 'Time zone',
          note: "Empty uses this computer's.",
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              TextField(
                controller: _zone,
                focusNode: _zoneFocus,
                placeholder: 'Europe/London',
                autocorrect: false,
                onSubmitted: (_) => _save(),
              ),
              // Part of the field's tap region, so a click on one doesn't
              // take the field's focus, and the list, first.
              for (final zone in matches)
                TextFieldTapRegion(
                  child: Pressable(
                    onTap: () {
                      _zone.text = zone;
                      _zoneFocus.unfocus();
                    },
                    builder: (context, hovered) => Container(
                      height: 28,
                      padding: const EdgeInsets.symmetric(horizontal: Space.s),
                      color: hovered ? palette.hover : null,
                      alignment: Alignment.centerLeft,
                      child: Text(
                        zone,
                        style: type.body.copyWith(color: palette.text),
                      ),
                    ),
                  ),
                ),
            ],
          ),
        ),
        Field(
          label: 'Languages',
          note: 'Most preferred first, at most 8. Empty uses en-US.',
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              for (final (i, tag) in _languages.indexed)
                SizedBox(
                  height: 32,
                  child: Row(
                    children: [
                      Expanded(
                        child: Text(
                          tag,
                          style: type.body.copyWith(color: palette.text),
                        ),
                      ),
                      // Each in its own place, shown or not, so the
                      // rows' controls line up.
                      _slot(
                        i > 0,
                        _glyph(
                          'chevron-up',
                          'Move $tag up',
                          () => _move(i, -1),
                        ),
                      ),
                      _slot(
                        i < _languages.length - 1,
                        _glyph(
                          'chevron-down',
                          'Move $tag down',
                          () => _move(i, 1),
                        ),
                      ),
                      _glyph(
                        'x',
                        'Remove $tag',
                        () => setState(() => _languages.removeAt(i)),
                      ),
                    ],
                  ),
                ),
              if (_languages.length < 8) ...[
                const SizedBox(height: Space.xs),
                ActionLine(
                  lead: TextField(
                    controller: _add,
                    placeholder: 'A language, such as en-GB or fr',
                    autocorrect: false,
                    onSubmitted: (_) => _addLanguage(),
                  ),
                  action: Button(label: 'Add', onPressed: _addLanguage),
                ),
              ],
            ],
          ),
        ),
      ],
    );
  }

  Widget _slot(bool shown, Widget child) => Visibility(
    visible: shown,
    maintainSize: true,
    maintainAnimation: true,
    maintainState: true,
    child: child,
  );

  Widget _glyph(String icon, String label, VoidCallback onTap) => GlyphButton(
    label: label,
    active: false,
    onTap: onTap,
    glyph: (color) => ExtensionGlyph(icon: icon, name: label, color: color),
  );
}
