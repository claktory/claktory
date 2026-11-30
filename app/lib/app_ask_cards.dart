// Requests about apps: installing or updating one, and an app asking for
// a secret its setup needs. Both are Claktory's action cards: their
// headings are drawn from what the request carries, never its agent's
// words.
import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'apps.dart' show AppReview, labelInSentence;
import 'controls.dart';
import 'decision.dart' show CardLine, CardRow;
import 'identity.dart';
import 'markdown.dart';
import 'mobile/input.dart';
import 'mobile/lines.dart' show KeepInSight;
import 'mobile/metrics.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'visible_codes.dart' show proseCodes;

/// "Install Weather 1.0.0?", or "Update Weather from 1.0.0 to 1.1.0?".
String appInstallHeading(AppInstallProposal proposal) {
  final app = proposal.permissions;
  return proposal.update
      ? 'Update ${app.name} from ${app.installedVersion} to ${app.version}?'
      : 'Install ${app.name} ${app.version}?';
}

/// "Weather asks for its API key".
String appSecretHeading(AppSecretEntry entry) =>
    '${entry.appName} asks for its ${labelInSentence(entry.label)}';

/// Where the value can go once it's saved: the app's sites, or nowhere.
String appSecretReach(AppSecretEntry entry) => entry.hosts.isEmpty
    ? "${entry.appName} can't reach the internet."
    : '${entry.appName} can send it to: ${entry.hosts.join(', ')}.';

/// The line once words are typed on a request that can't be talked on.
const onlyWithDismissLine = 'Your words go only with Dismiss.';

/// How an app's request ended, never with the value it asked for; null
/// when it ended as any request does (withdrawn, approved but not done).
String? appAskOutcome(AskPerson ask) {
  final dismissed = ask.state == AskPersonState.ASK_PERSON_STATE_DISMISSED;
  if (ask.hasAppSecret()) return dismissed ? 'Dismissed' : 'Saved';
  if (ask.hasAppInstall() && !dismissed && ask.actionError.isEmpty) {
    return ask.appInstall.update ? 'Updated' : 'Installed';
  }
  return null;
}

/// What an app to install says it does and can reach, and where it comes
/// from, as Install's own form shows it.
class AppInstallDetails extends StatelessWidget {
  const AppInstallDetails({super.key, required this.proposal});

  final AppInstallProposal proposal;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final description = proposal.permissions.description;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        if (description.isNotEmpty) ...[
          Text(
            description,
            style: TypeScale.of(context).body
                .copyWith(color: palette.textMuted),
          ),
          const SizedBox(height: Space.s),
        ],
        AppReview(permissions: proposal.permissions, source: proposal.source),
      ],
    );
  }
}

/// What an app asking for a secret needs it for, in its own words, and
/// where the value can go.
class AppSecretDetails extends StatelessWidget {
  const AppSecretDetails({super.key, required this.entry});

  final AppSecretEntry entry;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        if (entry.description.isNotEmpty) ...[
          Markdown(
            proseCodes(entry.description),
            color: palette.textMuted,
            shortLinks: true,
          ),
          const SizedBox(height: Space.s),
        ],
        Text(
          appSecretReach(entry),
          style: type.body.copyWith(color: palette.text),
        ),
      ],
    );
  }
}

/// An app's secret, typed or pasted into one hidden field: never a
/// draft, a recording or a file, nothing suggested or learned, and gone
/// once it's sent. Save is held while the field is empty; Dismiss takes
/// no words, since Claktory keeps none from this request.
class AppSecretAnswer extends StatefulWidget {
  const AppSecretAnswer({
    super.key,
    required this.entry,
    required this.busy,
    required this.status,
    required this.statusColor,
    required this.onSave,
    required this.onDismiss,
    this.autofocus = false,
  });

  final AppSecretEntry entry;
  final bool busy;

  /// How sending goes, or what went wrong; null for the card's own line.
  final String? status;
  final Color statusColor;

  /// Sends [value]; true once it's gone, so the field empties.
  final Future<bool> Function(String value) onSave;
  final VoidCallback onDismiss;
  final bool autofocus;

  @override
  State<AppSecretAnswer> createState() => _AppSecretAnswerState();
}

class _AppSecretAnswerState extends State<AppSecretAnswer> {
  final _value = TextEditingController();
  final _focus = FocusNode();

  @override
  void dispose() {
    _value.dispose();
    _focus.dispose();
    super.dispose();
  }

  void _save() {
    final value = _value.text.trim();
    if (widget.busy || value.isEmpty) return;
    unawaited(() async {
      if (await widget.onSave(value) && mounted) _value.clear();
    }());
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final entry = widget.entry;
    final label = labelInSentence(entry.label);
    return KeepInSight(
      focus: _focus,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          CallbackShortcuts(
            bindings: {
              const SingleActivator(LogicalKeyboardKey.enter): _save,
              const SingleActivator(LogicalKeyboardKey.numpadEnter): _save,
            },
            child: TextField(
              controller: _value,
              focusNode: _focus,
              kind: InputKind.secret,
              placeholder: entry.label,
              semanticsLabel: "${entry.appName}'s $label",
              autofocus: widget.autofocus,
              autocorrect: false,
              enableSuggestions: false,
              smartPunctuation: false,
              onSubmitted: (_) => _save(),
            ),
          ),
          const SizedBox(height: Space.s),
          ListenableBuilder(
            listenable: _value,
            builder: (context, _) => CardRow(
              line: CardLine(
                widget.status ??
                    'Kept in your secrets for ${entry.appName} alone. No '
                        'agent sees it.',
                color: widget.status == null
                    ? palette.textMuted
                    : widget.statusColor,
              ),
              quiet: [
                Button(
                  filled: true,
                  label: 'Dismiss',
                  onPressed: widget.busy ? null : widget.onDismiss,
                ),
              ],
              primary: Button(
                label: 'Save',
                primary: true,
                onPressed: widget.busy || _value.text.trim().isEmpty
                    ? null
                    : _save,
              ),
            ),
          ),
        ],
      ),
    );
  }
}
