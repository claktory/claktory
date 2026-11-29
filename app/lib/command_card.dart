// An Execute card (AskPerson.command): an agent asks the person to run a
// command on this Claktory's computer. What the card shows of it, in
// Claktory's words above the agent's:
// - Claktory's heading, "Run this command on <machine>?", never the
//   agent's title;
// - the command whole, as code with every hidden character by its code,
//   never Markdown, so nothing in it can pass for something else; with
//   its copy button;
// - where it runs and when it's stopped;
// - Claktory's warnings, in `danger`;
// - then the agent's reason, named as its.
// Once run, its run in place: how it's going or went, what it waits for,
// and its output, on the card only (never in History).
import 'dart:async';

import 'package:flutter/semantics.dart';
import 'package:flutter/widgets.dart';

import 'backend.dart';
import 'controls.dart';
import 'copy_button.dart';
import 'devices.dart' show thisDeviceKind;
import 'identity.dart';
import 'markdown.dart';
import 'mobile/haptics.dart';
import 'mobile/header.dart';
import 'mobile/metrics.dart';
import 'mobile/navigation.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'visible_codes.dart' show proseCodes, visibleCodes;

/// On a device other than the computer an Execute card's command runs on,
/// under its heading: it runs there.
String get commandElsewhereText =>
    'It runs there, not on this $thisDeviceKind.';

/// Whether [command] runs on the computer this app is on: the app beside
/// its Claktory, for a command on that computer, not one an agent placed on
/// another computer asks for.
bool commandRunsHere(Backend backend, AskCommand command) {
  if (!backend.localBackend || backend.target != null) return false;
  final home = backend.workspace.workspace.remote.machine;
  return home.isEmpty || command.machine.isEmpty || command.machine == home;
}

/// The Execute requests run from this device that stay in Needs you,
/// showing their run, until the person is done with them (Done, or leaving
/// Needs you), by their Needs you key ('agent:kai/7'): what a command does
/// is seen where it was asked. Held as Execute is sent, so a request never
/// leaves before its run shows.
class CommandRunsShown extends ChangeNotifier {
  CommandRunsShown._();

  static final _of = Expando<CommandRunsShown>();

  static CommandRunsShown of(Backend backend) =>
      _of[backend] ??= CommandRunsShown._();

  final _keys = <String>{};

  bool shows(String key) => _keys.contains(key);

  void hold(String key) {
    if (_keys.add(key)) notifyListeners();
  }

  /// Done with it: it leaves Needs you as an answered request does.
  void done(String key) {
    if (_keys.remove(key)) notifyListeners();
  }

  /// Needs you left: none stays for when it's opened again.
  void clear() {
    if (_keys.isEmpty) return;
    _keys.clear();
    notifyListeners();
  }
}

/// How often a run shown in Needs you is fetched again while it goes.
const commandRunFetchEvery = Duration(milliseconds: 1500);

/// The line over Done once a command was run from here: what its agent
/// sees, and, while it runs, that leaving doesn't stop it.
String commandRunsOnText(AskCommand command, String name) =>
    command.run.state == CommandRunState.COMMAND_RUN_STATE_RUNNING ||
        !command.hasRun()
    ? '$name sees what it prints. It keeps running if you leave.'
    : '$name sees what it printed.';

/// Claktory's heading on an Execute card.
String commandHeading(AskCommand command) => command.machine.isEmpty
    ? 'Run this command?'
    : 'Run this command on ${visibleCodes(command.machine)}?';

/// "2 min", "30 s", "1 h 30 min": how long a command may run.
String commandLimit(int seconds) {
  if (seconds < 60) return '$seconds s';
  if (seconds < 3600) {
    final minutes = seconds ~/ 60;
    final rest = seconds % 60;
    return rest == 0 ? '$minutes min' : '$minutes min $rest s';
  }
  final hours = seconds ~/ 3600;
  final minutes = (seconds % 3600) ~/ 60;
  return minutes == 0 ? '$hours h' : '$hours h $minutes min';
}

/// A command as code, with a copy button in its corner, always shown (a
/// request asks you to use it): every hidden character shown by its code;
/// the button copies it as it is.
class CommandBlock extends StatelessWidget {
  const CommandBlock(this.command, {super.key, this.label = 'Copy code'});

  final String command;

  /// What VoiceOver and TalkBack call its button: "Copy command" for
  /// Execute's, "Copy code" for a block in a request's words, which may be
  /// anything.
  final String label;

  @override
  Widget build(BuildContext context) => CopyCorner(
    text: command,
    label: label,
    always: true,
    // Wrapped, never scrolled sideways: all of it in sight, a long line's
    // end too (what runs is what's shown). Each of its lines numbered, so a
    // line wrapped on a narrow screen never reads as two, and each kept
    // clear of the button.
    child: ConstrainedBox(
      constraints: BoxConstraints(
        minHeight: touchFirst(context) ? Metrics.of(context).target : 0,
      ),
      child: MonoBlock(
        visibleCodes(command),
        numbered: true,
        end: Space.s + copyGutter(context),
      ),
    ),
  );
}

/// What an Execute card asks to run, and why: Claktory's heading, the
/// command, where and for how long, Claktory's warnings, then [name]'s
/// reason (the card's title and body).
class CommandFacts extends StatelessWidget {
  const CommandFacts({
    super.key,
    required this.ask,
    required this.name,
    required this.muted,
    this.compact = false,
  });

  final AskPerson ask;
  final String name;

  /// Dismissed or taken back: the heading no longer asks.
  final bool muted;

  /// Run from here and showing its run: the command in one muted line
  /// under the heading, the rest left to the run.
  final bool compact;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final command = ask.command;
    final limit = command.timeoutSeconds;
    final heading = Text(
      commandHeading(command),
      style: type.emphasis.copyWith(
        color: muted ? palette.textMuted : palette.text,
      ),
    );
    if (compact) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          heading,
          const SizedBox(height: Space.xs),
          Text(
            visibleCodes(command.command.trim()),
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: type.code.copyWith(color: palette.textMuted),
          ),
        ],
      );
    }
    final here = commandRunsHere(AppScope.of(context), command);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        heading,
        // Read before Execute: the heading names the computer, and a tap
        // on a phone would otherwise read as running it on the phone.
        if (!here) ...[
          const SizedBox(height: Space.xs),
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 3),
                child: ExtensionGlyph(
                  icon: 'monitor',
                  name: '',
                  color: palette.textMuted,
                  size: 14 * glyphGrowth(context),
                ),
              ),
              const SizedBox(width: Space.xs + 2),
              Expanded(
                child: Text(
                  commandElsewhereText,
                  style: type.body.copyWith(color: palette.textMuted),
                ),
              ),
            ],
          ),
        ],
        const SizedBox(height: Space.s),
        CommandBlock(command.command, label: 'Copy command'),
        const SizedBox(height: Space.xs),
        Text(
          [
            // The agent chose it: hidden characters by their codes.
            if (command.cwd.isNotEmpty) 'In ${visibleCodes(command.cwd)}',
            if (limit > 0) 'Stops after ${commandLimit(limit)}',
          ].join(' · '),
          style: type.caption.copyWith(color: palette.textMuted),
        ),
        for (final warning in command.warnings) ...[
          const SizedBox(height: Space.xs),
          _Warning(warning),
        ],
        if (ask.title.isNotEmpty || ask.body.isNotEmpty) ...[
          const SizedBox(height: Space.m),
          Text(
            "$name's reason",
            style: type.caption.copyWith(
              color: palette.textFaint,
              fontWeight: FontWeight.w500,
            ),
          ),
          if (ask.title.isNotEmpty)
            Text(
              proseCodes(ask.title),
              style: type.body.copyWith(color: palette.text),
            ),
          if (ask.body.isNotEmpty)
            Markdown(proseCodes(ask.body), color: palette.textMuted),
        ],
      ],
    );
  }
}

/// One of Claktory's warnings about a command, with its kind's glyph.
class _Warning extends StatelessWidget {
  const _Warning(this.warning);

  final CommandWarning warning;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final icon = switch (warning.kind) {
      CommandWarningKind.COMMAND_WARNING_KIND_REMOTE => 'network',
      CommandWarningKind.COMMAND_WARNING_KIND_SENSITIVE => 'key-round',
      CommandWarningKind.COMMAND_WARNING_KIND_PIPE_TO_SHELL => 'globe',
      _ => 'shield-alert',
    };
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Padding(
          padding: const EdgeInsets.only(top: 2),
          child: ExtensionGlyph(
            icon: icon,
            name: '',
            color: palette.danger,
            size: 14,
          ),
        ),
        const SizedBox(width: Space.xs + 2),
        Expanded(
          child: Text(
            warning.text,
            style: type.body.copyWith(color: palette.danger),
          ),
        ),
      ],
    );
  }
}

/// [output] without a terminal's escape sequences: CSI (colors, cursor
/// moves) and OSC (titles, links), which would show as codes otherwise.
String withoutTerminalCodes(String output) => output.replaceAll(
  RegExp(
    r'\x1B\[[0-?]*[ -/]*[@-~]'
    r'|\x1B\][^\x07\x1B]*(?:\x07|\x1B\\)'
    r'|\x1B[@-Z\\-_]',
  ),
  '',
);

/// A waiting Execute card in a line or two (Needs you, the agent's list):
/// Claktory's heading, then the command's first line, so cards for one
/// machine can be told apart, hidden characters by
/// their codes.
String commandSummary(AskCommand command) {
  final first = command.command
      .split('\n')
      .map((line) => line.trim())
      .firstWhere((line) => line.isNotEmpty, orElse: () => '');
  return first.isEmpty
      ? commandHeading(command)
      : '${commandHeading(command)}\n${visibleCodes(first)}';
}

/// How long [run] has gone so far, while it runs: counted here from when it
/// started (the backend sends its own count only to the conversation
/// showing), never less than what it last said.
Duration commandElapsed(CommandRun run, {DateTime? now}) {
  final since =
      (now ?? DateTime.now()).millisecondsSinceEpoch - run.startedMs.toInt();
  final said = run.durationMs.toInt();
  return Duration(
    milliseconds: run.startedMs > 0 && since > said ? since : said,
  );
}

/// How an Execute card's run is going or went, in a line: "Running · 12s",
/// "Finished · 1.2s", "Exited with code 1 · 3.4s", "Stopped after 2 min".
/// While it runs, whole seconds as they pass ([commandElapsed]).
String commandRunLine(AskCommand command, {DateTime? now}) {
  final run = command.run;
  final took = formatDuration(Duration(milliseconds: run.durationMs.toInt()));
  return switch (run.state) {
    CommandRunState.COMMAND_RUN_STATE_RUNNING =>
      'Running · ${formatDuration(commandElapsed(run, now: now), whole: true)}',
    CommandRunState.COMMAND_RUN_STATE_EXITED when run.exitCode == 0 =>
      'Finished · $took',
    CommandRunState.COMMAND_RUN_STATE_EXITED =>
      'Exited with code ${run.exitCode} · $took',
    CommandRunState.COMMAND_RUN_STATE_TIMED_OUT =>
      command.timeoutSeconds > 0
          ? 'Stopped after ${commandLimit(command.timeoutSeconds)}, '
                'as it ran too long'
          : 'Stopped, as it ran too long',
    CommandRunState.COMMAND_RUN_STATE_FAILED_TO_START => "Couldn't start",
    CommandRunState.COMMAND_RUN_STATE_INTERRUPTED => 'Stopped',
    _ => '',
  };
}

/// An Execute card's run, under the card once it's run: how it's going or
/// went, what it waits for, where it was run from, and what it printed
/// (the end of it), on the card only.
class CommandRunView extends StatelessWidget {
  const CommandRunView({super.key, required this.command});

  final AskCommand command;

  /// How tall its output gets before it scrolls: about 20 lines.
  static const outputHeight = 320.0;

  /// How many of its last lines a phone shows in the page's own scroll,
  /// the rest under Show all.
  static const phoneLines = 20;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final run = command.run;
    final running = run.state == CommandRunState.COMMAND_RUN_STATE_RUNNING;
    final failed = commandRunFailed(run);
    // The app on the computer the command runs on: the sensor is right
    // there, and only its own run should have it touched.
    final here = commandRunsHere(AppScope.of(context), command);
    // As printed, less its terminal codes (colors, titles), with every
    // hidden or reordering character by its code, so nothing in it can
    // make a failure read as a success.
    final output = visibleCodes(withoutTerminalCodes(run.output));
    final phone = isPhoneLayout(context);
    final lines = output.endsWith('\n')
        ? output.substring(0, output.length - 1).split('\n')
        : output.split('\n');
    final cut = phone && lines.length > phoneLines;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text.rich(
          TextSpan(
            children: [
              // While it runs, counting up each second.
              WidgetSpan(
                alignment: PlaceholderAlignment.baseline,
                baseline: TextBaseline.alphabetic,
                child: _RunLine(
                  command: command,
                  running: running,
                  style: type.caption.copyWith(
                    color: failed ? palette.danger : palette.text,
                    fontWeight: FontWeight.w500,
                  ),
                ),
              ),
              if (run.device.isNotEmpty)
                TextSpan(
                  text: ' · Run from ${run.device}',
                  style: TextStyle(color: palette.textFaint),
                ),
            ],
          ),
          style: type.caption,
        ),
        if (run.error.isNotEmpty) ...[
          const SizedBox(height: Space.xs),
          Text(run.error, style: type.body.copyWith(color: palette.textMuted)),
        ],
        if (running && run.waiting.isNotEmpty) ...[
          const SizedBox(height: Space.xs),
          Text(
            here
                ? '${run.waiting} Only touch the sensor if you started this.'
                : run.waiting,
            style: type.body.copyWith(color: palette.signal),
          ),
        ],
        if (run.output.isNotEmpty) ...[
          const SizedBox(height: Space.s),
          if (run.outputTruncated || cut)
            Padding(
              padding: const EdgeInsets.only(bottom: Space.xs),
              child: Text(
                'Showing the end',
                style: type.caption.copyWith(color: palette.textFaint),
              ),
            ),
          // What people paste, an error's above all.
          CopyCorner(
            text: output,
            label: 'Copy output',
            always: true,
            // On a phone its last lines in the page's own scroll, never a
            // box scrolling inside it; elsewhere the end first, where what
            // it printed last is.
            child: MonoBlock(
              cut
                  ? lines.sublist(lines.length - phoneLines).join('\n')
                  : output,
              maxHeight: phone ? null : outputHeight,
              sideways: true,
              end: Space.s + copyGutter(context),
            ),
          ),
          if (cut)
            Align(
              alignment: AlignmentDirectional.centerStart,
              child: Padding(
                padding: const EdgeInsets.only(top: Space.xs),
                child: Button(
                  label: 'Show all',
                  onPressed: () => _showAll(context, output),
                ),
              ),
            ),
        ],
      ],
    );
  }

  /// The whole output on a page of its own, over the request.
  void _showAll(BuildContext context, String output) {
    final routes = PhoneRoutes.of(context);
    if (routes == null) return;
    unawaited(
      routes.push<void>(
        PhoneRoute(
          id: 'command-output:${command.command.hashCode}',
          builder: (context) => _OutputPage(output: output),
        ),
      ),
    );
  }
}

/// Whether [run] went wrong: it couldn't start, was stopped, ran too long,
/// or exited with a code other than 0.
bool commandRunFailed(CommandRun run) =>
    run.state == CommandRunState.COMMAND_RUN_STATE_FAILED_TO_START ||
    run.state == CommandRunState.COMMAND_RUN_STATE_INTERRUPTED ||
    run.state == CommandRunState.COMMAND_RUN_STATE_TIMED_OUT ||
    (run.state == CommandRunState.COMMAND_RUN_STATE_EXITED &&
        run.exitCode != 0);

/// A run's whole output on a phone, on a page of its own: Back goes back
/// to the request.
class _OutputPage extends StatelessWidget {
  const _OutputPage({required this.output});

  final String output;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        PhoneHeader(
          leading: HeaderButton.back(
            onTap: () => PhoneRoutes.of(context)?.pop<void>(),
          ),
          title: Text(
            'Output',
            style: PhoneType.emphasis.copyWith(color: palette.text),
          ),
        ),
        Expanded(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(Space.l),
            child: CopyCorner(
              text: output,
              label: 'Copy output',
              always: true,
              child: MonoBlock(
                output,
                sideways: true,
                end: Space.s + copyGutter(context),
              ),
            ),
          ),
        ),
      ],
    );
  }
}

/// Monospace text in a code block's well (the sidebar's fill, a hairline,
/// the panel's radius), its lines wrapped rather than scrolled sideways.
/// With [maxHeight], it scrolls inside past that, starting at its end.
class MonoBlock extends StatelessWidget {
  const MonoBlock(
    this.text, {
    super.key,
    this.maxHeight,
    this.numbered = false,
    this.end = Space.m,
    this.sideways = false,
  });

  final String text;
  final double? maxHeight;

  /// Its lines kept as printed, scrolling sideways in a narrow place
  /// rather than wrapping mid-token: a program's output, aligned in
  /// columns.
  final bool sideways;

  /// The room on its right, past its lines.
  final double end;

  /// Each line numbered in a faint gutter: where one ends shows, however
  /// it wraps.
  final bool numbered;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final style = TypeScale.of(context).code.copyWith(color: palette.text);
    final lines = text.split('\n');
    final gutter = '${lines.length}'.length;
    final body = Padding(
      padding: EdgeInsets.fromLTRB(
        Space.m,
        Space.s + 2,
        sideways ? Space.m : end,
        Space.s + 2,
      ),
      child: !numbered
          ? Text(text, style: style, softWrap: !sideways)
          : Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                for (final (i, line) in lines.indexed)
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      ExcludeSemantics(
                        child: Text(
                          '${i + 1}'.padLeft(gutter),
                          style: style.copyWith(color: palette.textFaint),
                        ),
                      ),
                      const SizedBox(width: Space.s),
                      Expanded(child: Text(line, style: style)),
                    ],
                  ),
              ],
            ),
    );
    return Container(
      width: double.infinity,
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: palette.sidebar,
        borderRadius: BorderRadius.circular(Radii.panel),
        border: Border.all(color: palette.hairline),
      ),
      child: switch ((
        // Its lines go under nothing: they end short of what's on its
        // right (a copy button), and scroll there.
        sideways
            ? Padding(
                padding: EdgeInsets.only(right: end - Space.m),
                child: SingleChildScrollView(
                  scrollDirection: Axis.horizontal,
                  primary: false,
                  child: body,
                ),
              )
            : body,
        maxHeight,
      )) {
        (final shown, null) => shown,
        (final shown, final most?) => ConstrainedBox(
          constraints: BoxConstraints(maxHeight: most),
          child: SingleChildScrollView(
            reverse: true,
            primary: false,
            child: shown,
          ),
        ),
      },
    );
  }
}

/// [command]'s run line ([commandRunLine]), again each second while it
/// runs.
class _RunLine extends StatefulWidget {
  const _RunLine({
    required this.command,
    required this.running,
    required this.style,
  });

  final AskCommand command;
  final bool running;
  final TextStyle style;

  @override
  State<_RunLine> createState() => _RunLineState();
}

class _RunLineState extends State<_RunLine> {
  Timer? _tick;

  @override
  void initState() {
    super.initState();
    _sync();
  }

  @override
  void didUpdateWidget(_RunLine old) {
    super.didUpdateWidget(old);
    if (old.running && !widget.running) _ended();
    _sync();
  }

  /// Said once as it ends ("Finished", "Exited with code 1"), never each
  /// second of its count; and, on a phone with its request in front, felt.
  void _ended() {
    final said = commandRunLine(widget.command).split(' · ').first;
    if (said.isNotEmpty) {
      unawaited(
        SemanticsService.sendAnnouncement(
          View.of(context),
          said,
          Directionality.of(context),
        ),
      );
    }
    final inFront =
        (ModalRoute.of(context)?.isCurrent ?? true) &&
        WidgetsBinding.instance.lifecycleState != AppLifecycleState.paused &&
        WidgetsBinding.instance.lifecycleState != AppLifecycleState.hidden;
    if (!inFront || !isPhoneLayout(context)) return;
    unawaited(
      commandRunFailed(widget.command.run)
          ? Haptics.warning()
          : Haptics.success(),
    );
  }

  void _sync() {
    if (widget.running) {
      _tick ??= Timer.periodic(
        const Duration(seconds: 1),
        (_) => setState(() {}),
      );
    } else {
      _tick?.cancel();
      _tick = null;
    }
  }

  @override
  void dispose() {
    _tick?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) =>
      Text(commandRunLine(widget.command), style: widget.style);
}
