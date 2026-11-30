import 'dart:async';

import 'package:flutter/foundation.dart'
    show TargetPlatform, defaultTargetPlatform;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'account.dart' show signInPutOff;
import 'apps.dart' show appOfGrantee;
import 'avatar.dart';
import 'backend.dart';
import 'card_answer.dart';
import 'characters/character.dart';
import 'claktory_identity.dart' show claktoryNameInText;
import 'computers.dart' show computersUsing;
import 'connectors.dart';
import 'controls.dart';
import 'decision.dart';
import 'dictation.dart' show cardWordsIn;
import 'errands/browser_agent.dart' show browserRefusal;
import 'extensions.dart' show logTime;
import 'focus_mode.dart' show leaveFocusModeForAgent;
import 'forms.dart';
import 'identity.dart';
import 'ipad/link_drag.dart' show LinkDrag;
import 'mobile/drawer.dart' show largeText;
import 'mobile/metrics.dart' show TypeScale;
import 'mobile/presentation.dart' show showPanel;
import 'mobile/input.dart' show InputKind;
import 'people/messages_setup.dart' show secretClipboard;
import 'people/secret_clipboard.dart' show clearWhenDue;
import 'loopback_forward.dart' show openLink;
import 'markdown.dart';
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'selection.dart';
import 'resources.dart' show formatBytes;
import 'usage.dart' show formatAge;
import 'usage_wait.dart' show atWork, usageWaitLine;
import 'visible_codes.dart' show hiddenRune, proseCodes, runeCode;
import 'recovery_key.dart' show AccountRecoveryKey;
import 'settings_shell.dart' show SettingAnchor;

/// How long a value shown stays on screen.
const secretShownFor = Duration(seconds: 30);

/// How long a copied value stays on the clipboard.
const secretCopiedFor = Duration(minutes: 1);

VaultState _vault(Backend backend) => backend.workspace.workspace.vault;

/// That [secret] has a value another secret in [vault] has too
/// ([SecretInfo.sameValueAs]), so where Claktory hides it in what agents
/// read it may show as that one; null when none does.
String? sameValueLine(VaultState vault, SecretInfo secret) {
  final names = [
    for (final id in secret.sameValueAs)
      if (vault.secrets.where((other) => other.id == id).firstOrNull
          case final other?)
        other.name,
  ];
  if (names.isEmpty) return null;
  final listed = names.length == 1
      ? names.single
      : '${names.take(names.length - 1).join(', ')} and ${names.last}';
  return 'Same value as $listed, so where Claktory hides it, it may show as '
      '${names.length == 1 ? names.single : 'one of those'} instead.';
}

/// A secret's description asks what it grants: agents, the Map and the
/// Secrets panel show it, and a vague one ("a Cloudflare secret") reads as
/// more than it is.
const secretGrantsLabel = 'What it can do';
const secretGrantsNote =
    'Say exactly what it grants: its permissions and what they reach. Agents '
    'and the Map show it.';
const secretGrantsExample = 'Cloudflare: DNS Edit on claktory.com';

/// An agent's name, or an app's for a secret given to one ("app:telegram"),
/// or the id when the app doesn't know it.
String _agentName(Backend backend, String id) =>
    backend.workspace.agent(id)?.name ??
    appOfGrantee(backend.workspace.workspace, id)?.name ??
    id;

/// Settings → Secrets: the secrets with what's given to whom, and adding
/// them (agents' requests show only in their conversations). The backend keeps
/// them encrypted from the start; there's nothing to set up or unlock.
class SecretsSettings extends StatelessWidget {
  const SecretsSettings({super.key});

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.workspace,
      builder: (context, _) {
        final palette = Palette.of(context);
        final vault = _vault(backend);
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (vault.exists && !vault.unlocked) ...[
              _Locked(
                account: backend.workspace.workspace.hasAccount()
                    ? backend.workspace.workspace.account
                    : null,
                why: vault.lockedWhy,
              ),
              const SizedBox(height: Space.l),
            ],
            // The account's recovery key (#239): covered, and a new one
            // to use here only if the person made it. Claktory's alert
            // sends them here.
            const SettingAnchor(
              id: 'recovery-key',
              child: AccountRecoveryKey(),
            ),
            // Agents' proposals to connect a service, the same way.
            for (final proposal in vault.proposals)
              Padding(
                padding: const EdgeInsets.only(bottom: Space.l),
                child: ConnectProposalCard(
                  proposal,
                  key: ValueKey(proposal.id),
                ),
              ),
            const OtherConnectFlows(),
            if (vault.secrets.isEmpty)
              Text(
                'No secrets yet.',
                style: TypeScale.of(context).body
                    .copyWith(color: palette.textFaint),
              )
            else
              for (final secret in vault.secrets)
                SettingAnchor(
                  key: ValueKey(secret.id),
                  id: 'secret:${secret.name}',
                  child: _SecretRow(secret: secret),
                ),
            const SizedBox(height: Space.s),
            SettingAnchor(
              id: 'add-secret',
              child: Wrap(
                spacing: Space.s,
                runSpacing: Space.s,
                children: [
                  if (vault.connectors.isNotEmpty)
                    Button(
                      label: 'Connect a service…',
                      onPressed: () => showModal(
                        context,
                        (context, close) => ConnectServiceForm(close: close),
                      ),
                    ),
                  Button(
                    label: 'Add a secret…',
                    onPressed: () => showModal(
                      context,
                      (context, close) => SecretForm(close: close),
                    ),
                  ),
                  Button(
                    label: 'Paste .env…',
                    onPressed: () => showModal(
                      context,
                      (context, close) => EnvForm(close: close),
                    ),
                  ),
                ],
              ),
            ),
            const SizedBox(height: Space.l),
            Text(
              'Agents use secrets without seeing them, and Claktory hides '
              'them in everything agents read. An agent you give a secret to '
              'could still find a way to reveal it, so give each agent only '
              'what it needs.',
              style: TypeScale.of(context).caption
                  .copyWith(color: palette.textFaint),
            ),
          ],
        );
      },
    );
  }
}

/// Locked since a restart, and why: the backend's words
/// (VaultState.locked_why: claktory.com can't be reached, the account no
/// longer opens them, they open with the passphrase…), or that this
/// Claktory was removed from the account. The recovery key opens them
/// meanwhile.
class _Locked extends StatelessWidget {
  const _Locked({required this.account, this.why = ''});

  /// This Claktory's account, when it has one.
  final ClaktoryAccount? account;

  /// Why they're locked, in the backend's words; empty from a backend
  /// before it said.
  final String why;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final account = this.account;
    final removed =
        account?.state == ClaktoryAccountState.CLAKTORY_ACCOUNT_STATE_REVOKED;
    // Covered by the account's key (#239): that's the one that opens them
    // (Abbacchio's row 1727).
    final covered = AppScope.of(context)
        .workspace
        .workspace
        .vault
        .recoveryKeyCovered;
    final why = removed || this.why.isEmpty
        ? null
        : 'Secrets are locked. ${this.why}';
    final said =
        why ??
        (account == null
            ? "Secrets are locked. Agents can't use them until you unlock them."
            : removed
            ? 'Secrets are locked because this Claktory was removed from your '
                  'account. Sign in again to unlock them, or use '
                  '${covered ? "your account's" : "this Claktory's"} recovery '
                  'key.'
            // Signed in: the backend's own words; none while it's asking.
            : 'Secrets are locked. '
                  '${account.problem.isEmpty ? 'Opening them…' : account.problem}');
    return Container(
      padding: const EdgeInsets.all(Space.m),
      decoration: BoxDecoration(
        color: palette.signal.withValues(alpha: 0.06),
        border: Border.all(color: palette.signal.withValues(alpha: 0.4)),
        borderRadius: BorderRadius.circular(Radii.panel),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            said,
            style: TypeScale.of(context).body.copyWith(color: palette.text),
          ),
          const SizedBox(height: Space.m),
          Wrap(
            spacing: Space.s,
            runSpacing: Space.s,
            children: [
              // Signing in again also opens them by themselves after later
              // restarts, so it comes first.
              if (removed)
                Button(
                  label: 'Sign in again…',
                  primary: true,
                  onPressed: () =>
                      signInPutOff(AppScope.of(context)).value = false,
                ),
              Button(
                label: removed
                    ? 'Use recovery key…'
                    : 'Unlock with recovery key…',
                onPressed: () => showModal(
                  context,
                  (context, close) => UnlockSecretsForm(close: close),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}

/// "Unlock with recovery key": the key, and the backend's word when it
/// isn't right.
class UnlockSecretsForm extends StatefulWidget {
  const UnlockSecretsForm({super.key, required this.close});

  final VoidCallback close;

  @override
  State<UnlockSecretsForm> createState() => _UnlockSecretsFormState();
}

class _UnlockSecretsFormState extends State<UnlockSecretsForm> {
  final _key = TextEditingController();
  var _busy = false;
  String? _error;

  @override
  void dispose() {
    _key.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    if (_busy || _key.text.trim().isEmpty) return;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await AppScope.of(context).unlockVault(_key.text.trim());
      widget.close();
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = failure.message;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) => FormFrame(
    title: 'Unlock with recovery key',
    // Covered by the account's key (#239), that one opens them; else each
    // Claktory has its own (Abbacchio's row 1727).
    body: AppScope.of(context).workspace.workspace.vault.recoveryKeyCovered
        ? "Enter your account's recovery key. It opens the secrets on "
              '${claktoryNameInText(AppScope.of(context))}.'
        : 'Enter the recovery key saved for '
              '${claktoryNameInText(AppScope.of(context))}. Each Claktory has '
              'its own.',
    fields: [
      Field(
        label: 'Recovery key',
        child: TextField(
          controller: _key,
          autofocus: true,
          // Typed or pasted as it is.
          autocorrect: false,
          textCapitalization: TextCapitalization.none,
          onSubmitted: (_) => _submit(),
        ),
      ),
    ],
    error: _error,
    submitLabel: _busy ? 'Unlocking…' : 'Unlock',
    onSubmit: _busy ? null : _submit,
    onCancel: widget.close,
  );
}

/// A toggle with its label (and a note under it) beside it.
class _ToggleRow extends StatelessWidget {
  const _ToggleRow({
    required this.label,
    required this.value,
    required this.onChanged,
    this.note,
    this.limits = const [],
  });

  final String label;
  final String? note;

  /// What limits its use, under the note (an errand agent's, row 1711).
  final List<String> limits;
  final bool value;
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return ToggleTap(
      value: value,
      onChanged: onChanged,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: Toggle(value: value, label: label, onChanged: onChanged),
          ),
          const SizedBox(width: Space.m),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                // Muted while it can't be changed.
                Text(
                  label,
                  style: TypeScale.of(context).body.copyWith(
                    color: onChanged == null ? palette.textMuted : palette.text,
                  ),
                ),
                if (note != null)
                  Text(
                    note!,
                    style: TypeScale.of(context).caption.copyWith(
                      color: onChanged == null
                          ? palette.textFaint
                          : palette.textMuted,
                    ),
                  ),
                for (final limit in limits)
                  Text(
                    limit,
                    style: TypeScale.of(context).caption
                        .copyWith(color: palette.textMuted),
                  ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

/// The switch that makes every command using a secret wait for the
/// person's Allow (SecretInfo.ask_each_time), and what it does.
const askEachTimeLabel = 'Ask each time';
const askEachTimeNote =
    "Each command that uses it waits until you allow it. Apps can't use "
    'it.';

/// One secret: its name, what it's for, whom it's given to and when it was
/// last used. Opened, its values (hidden, or shown for 30 seconds), Copy,
/// giving and taking back, Edit, Delete, and its recent use.
class _SecretRow extends StatefulWidget {
  const _SecretRow({required this.secret});

  final SecretInfo secret;

  @override
  State<_SecretRow> createState() => _SecretRowState();
}

class _SecretRowState extends State<_SecretRow> {
  var _open = false;

  /// The values while they're shown, by variable; never kept beyond that.
  Map<String, String>? _shown;
  DateTime? _shownAt;
  Timer? _hide;

  /// What happened last ("Copied…"), or why it couldn't.
  String? _note;
  var _noteIsError = false;

  List<SecretUse>? _uses;

  /// Ask each time is being set.
  var _setting = false;

  @override
  void dispose() {
    _hide?.cancel();
    _shown = null;
    _site.dispose();
    super.dispose();
  }

  SecretInfo get secret => widget.secret;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    // Found by search or a link: open, to look at it or what uses it.
    SettingAnchor.opensWith(context, () {
      if (!_open) unawaited(_toggle());
    });
  }

  void _say(String? note, {bool error = false}) => setState(() {
    _note = note;
    _noteIsError = error;
  });

  Future<void> _toggle() async {
    setState(() => _open = !_open);
    if (_open) await _loadUses();
  }

  Future<void> _loadUses() async {
    try {
      final uses = await AppScope.of(context)
          .listSecretUses(secret.id, limit: 10);
      if (mounted) setState(() => _uses = uses);
    } on RequestFailure {
      if (mounted) setState(() => _uses = const []);
    }
  }

  /// The values, fetched as the person.
  Future<Map<String, String>?> _fetch() async {
    final backend = AppScope.of(context);
    Map<String, String>? values;
    try {
      final entries = await backend.revealSecret(secret.id);
      values = {for (final entry in entries) entry.variable: entry.value};
    } on RequestFailure catch (failure) {
      if (mounted) _say(failure.message, error: true);
    }
    return values;
  }

  Future<void> _show() async {
    final values = await _fetch();
    if (values == null || !mounted) return;
    _hide?.cancel();
    setState(() {
      _shown = values;
      _shownAt = DateTime.now();
      _note = null;
    });
    _hide = Timer(secretShownFor, _hideValues);
  }

  void _hideValues() {
    _hide?.cancel();
    if (mounted) {
      setState(() {
        _shown = null;
        _shownAt = null;
      });
    }
  }

  Future<void> _copy(String variable) async {
    final value = (_shown ?? await _fetch())?[variable];
    if (value == null || !mounted) return;
    final copied = await copySecret(value);
    if (!mounted) return;
    _say(
      copied
          ? 'Copied. The clipboard clears in a minute.'
          : "Couldn't copy. Another app is using the clipboard. Try again.",
    );
  }

  Future<void> _askEachTime(bool on) async {
    setState(() {
      _setting = true;
      _note = null;
    });
    try {
      await AppScope.of(context).setSecretAskEachTime(secret.id, on);
    } on RequestFailure catch (failure) {
      if (mounted) _say(failure.message, error: true);
    } finally {
      if (mounted) setState(() => _setting = false);
    }
  }

  /// Gives it to an agent: in full, or with [fillOnly] only for Claktory's
  /// browser to fill in on its sites (#435). Either replaces the other, so
  /// an agent that has it the other way can be picked.
  Future<void> _give({bool fillOnly = false}) async {
    final backend = AppScope.of(context);
    final given = {
      for (final grant in secret.grants)
        if (grant.fillOnly == fillOnly) grant.agentId,
    };
    final agents = [
      for (final agent in backend.workspace.workspace.agents)
        if (!given.contains(agent.id)) agent,
    ];
    if (agents.isEmpty) {
      _say('Every agent has it already.');
      return;
    }
    Agent? agent;
    await showModal(
      context,
      (context, close) => _AgentPicker(
        title: fillOnly
            ? 'Whose browser may fill in ${secret.name}?'
            : 'Give ${secret.name} to',
        agents: agents,
        refusal: fillOnly ? browserRefusal : null,
        pick: (picked) {
          agent = picked;
          close();
        },
        close: close,
      ),
    );
    final picked = agent;
    if (picked == null || !mounted) return;
    try {
      await giveSecret(context, secret, picked, fillOnly: fillOnly);
    } on RequestFailure catch (failure) {
      if (mounted) _say(failure.message, error: true);
    }
  }

  /// The site being typed in to add, and whether the list is being set.
  final _site = TextEditingController();
  var _settingSites = false;

  /// Replaces where Claktory's browser may fill it in: refused, the
  /// backend's reason shows as it is.
  Future<bool> _setSites(List<String> sites) async {
    setState(() {
      _settingSites = true;
      _note = null;
    });
    try {
      await AppScope.of(context).setSecretSites(secret.id, sites);
      return true;
    } on RequestFailure catch (failure) {
      if (mounted) _say(failure.message, error: true);
      return false;
    } finally {
      if (mounted) setState(() => _settingSites = false);
    }
  }

  Future<void> _addSite() async {
    final site = _site.text.trim();
    if (site.isEmpty || _settingSites) return;
    if (await _setSites([...secret.sites, site]) && mounted) _site.clear();
  }

  /// Its sites (#435): where Claktory's browser may fill it in for an
  /// agent's errand, each with Remove, and a field to add one.
  List<Widget> _sites(BuildContext context, Palette palette) {
    final type = TypeScale.of(context);
    final sites = secret.sites;
    return [
      Text(
        'Sites',
        style: type.caption.copyWith(
          color: palette.textMuted,
          fontWeight: FontWeight.w500,
        ),
      ),
      Text(
        sites.isEmpty
            ? "Claktory's browser doesn't fill it in anywhere yet. Add a "
                  'site, such as https://shop.example, where it may.'
            : "Claktory's browser fills it in only on these sites.",
        style: type.caption.copyWith(color: palette.textFaint),
      ),
      // Asks each time: no errand can wait for an Allow, so it's filled
      // nowhere (Ghiaccio).
      if (sites.isNotEmpty && secret.askEachTime)
        Text(
          "It asks each time, so it isn't filled in anywhere. Turn off Ask "
          "each time to let Claktory's browser fill it in.",
          style: type.caption.copyWith(color: palette.signal),
        ),
      const SizedBox(height: Space.xs),
      for (final site in sites)
        Padding(
          padding: const EdgeInsets.only(bottom: Space.xs),
          child: Row(
            children: [
              Expanded(
                child: Text(
                  site,
                  style: type.body.copyWith(
                    fontFamily: TextStyles.mono,
                    color: palette.text,
                  ),
                ),
              ),
              const SizedBox(width: Space.s),
              Button(
                label: 'Remove',
                onPressed: _settingSites
                    ? null
                    : () => _setSites([
                        for (final each in sites)
                          if (each != site) each,
                      ]),
              ),
            ],
          ),
        ),
      Row(
        children: [
          Expanded(
            child: CallbackShortcuts(
              bindings: {
                const SingleActivator(LogicalKeyboardKey.enter): _addSite,
              },
              child: TextField(
                controller: _site,
                placeholder: 'https://shop.example',
                kind: InputKind.url,
                semanticsLabel: 'A site to fill it in on',
              ),
            ),
          ),
          const SizedBox(width: Space.s),
          ListenableBuilder(
            listenable: _site,
            builder: (context, _) => Button(
              label: 'Add site',
              onPressed: _settingSites || _site.text.trim().isEmpty
                  ? null
                  : _addSite,
            ),
          ),
        ],
      ),
    ];
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final given = [
      for (final grant in secret.grants)
        grant.fillOnly
            ? '${_agentName(backend, grant.agentId)} (fill in only)'
            : _agentName(backend, grant.agentId),
    ];
    final now = DateTime.now();
    final summary = [
      if (secret.hasConnection())
        connectionSummary(backend, secret)
      else
        given.isEmpty
            ? 'Not given to any agent'
            : 'Given to ${given.join(', ')}',
      if (secret.lastUsedMs > 0)
        'Last used ${formatAge(secret.lastUsedMs.toInt(), now)}'
            '${secret.lastUsedBy.isEmpty ? '' : ' by ${_agentName(backend, secret.lastUsedBy)}'}',
      if (secret.ownerAgentId.isNotEmpty)
        'Saved by ${_agentName(backend, secret.ownerAgentId)}',
      if (secret.askEachTime) 'Asks each time',
      if (computersUsing(backend.workspace.workspace, secret)
          case final computers when computers.isNotEmpty)
        'Used on ${computers.join(', ')}',
    ].join(' · ');
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.xs),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Unselectable(
            child: Semantics(
              button: true,
              label: secret.name,
              child: Pressable(
                onTap: _toggle,
                builder: (context, hovered) => AnimatedContainer(
                  duration: Motion.fast,
                  padding: const EdgeInsets.symmetric(
                    horizontal: Space.s,
                    vertical: Space.s,
                  ),
                  decoration: BoxDecoration(
                    color: hovered ? palette.hover : null,
                    borderRadius: BorderRadius.circular(Radii.control),
                  ),
                  child: Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      SizedBox(
                        width: Space.m + 2,
                        height: 20,
                        child: Align(
                          alignment: Alignment.centerLeft,
                          child: AnimatedRotation(
                            turns: _open ? 0.25 : 0,
                            duration: Motion.fast,
                            curve: Curves.easeOut,
                            child: Chevron(
                              color: hovered
                                  ? palette.textMuted
                                  : palette.textFaint,
                              down: false,
                            ),
                          ),
                        ),
                      ),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              secret.name,
                              style: TypeScale.of(context).label
                                  .copyWith(color: palette.text),
                            ),
                            if (secret.description.isNotEmpty)
                              Text(
                                secret.description,
                                maxLines: _open ? null : 2,
                                overflow: _open ? null : TextOverflow.ellipsis,
                                style: TypeScale.of(context).body
                                    .copyWith(color: palette.textMuted),
                              ),
                            if (secret.hasConnection())
                              ConnectionHeadline(secret: secret)
                            else if (secret.hasExport())
                              ExportHeadline(secret: secret),
                            if (secret.variables.isNotEmpty)
                              Text(
                                [
                                  for (final variable in secret.variables)
                                    variable.name,
                                ].join(', '),
                                style: TypeScale.of(context).caption.copyWith(
                                  fontFamily: TextStyles.mono,
                                  color: palette.textFaint,
                                ),
                              ),
                            Text(
                              summary,
                              style: TypeScale.of(context).caption
                                  .copyWith(color: palette.textFaint),
                            ),
                            if (sameValueLine(_vault(backend), secret)
                                case final same?)
                              Text(
                                same,
                                style: TypeScale.of(context).caption
                                    .copyWith(color: palette.textMuted),
                              ),
                            for (final warning in secret.warnings)
                              Text(
                                warning,
                                style: TypeScale.of(context).caption
                                    .copyWith(color: palette.danger),
                              ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
          if (_open)
            secret.hasConnection()
                ? Padding(
                    padding: const EdgeInsets.fromLTRB(
                      Space.s + Space.m + 2,
                      0,
                      Space.s,
                      Space.m,
                    ),
                    child: ConnectionDetails(secret: secret),
                  )
                : _details(context, palette, backend),
        ],
      ),
    );
  }

  Widget _details(BuildContext context, Palette palette, Backend backend) {
    final shown = _shown;
    final shownAt = _shownAt;
    final uses = _uses;
    return Padding(
      padding: const EdgeInsets.fromLTRB(
        Space.s + Space.m + 2,
        Space.xs,
        Space.s,
        Space.m,
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (secret.hasExport()) ...[
            AccessLines(
              access: secret.export.access,
              resources: secret.export.resources,
              expiresMs: secret.export.expiresMs.toInt(),
            ),
            const SizedBox(height: Space.m),
          ],
          for (final variable in secret.variables)
            Padding(
              padding: const EdgeInsets.only(bottom: Space.xs),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          variable.file
                              ? '${variable.name} (file)'
                              : variable.name,
                          style: TypeScale.of(context).caption.copyWith(
                            fontFamily: TextStyles.mono,
                            color: palette.textMuted,
                          ),
                        ),
                        Text(
                          shown?[variable.name] ??
                              (variable.hint.isEmpty
                                  ? '••••••'
                                  : '••••••${variable.hint}'),
                          style: TypeScale.of(context).body.copyWith(
                            fontFamily: TextStyles.mono,
                            color: palette.text,
                          ),
                        ),
                      ],
                    ),
                  ),
                  const SizedBox(width: Space.s),
                  Button(label: 'Copy', onPressed: () => _copy(variable.name)),
                ],
              ),
            ),
          Wrap(
            spacing: Space.s,
            runSpacing: Space.s,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Button(
                label: shown == null ? 'Show' : 'Hide',
                onPressed: shown == null ? _show : _hideValues,
              ),
              if (shownAt != null)
                Ticking(
                  active: true,
                  builder: (context, now) {
                    final left =
                        secretShownFor.inSeconds -
                        now.difference(shownAt).inSeconds;
                    return Text(
                      'Hides in ${left < 0 ? 0 : left}s',
                      style: TypeScale.of(context).caption.copyWith(
                        color: palette.textFaint,
                        fontFeatures: const [FontFeature.tabularFigures()],
                      ),
                    );
                  },
                ),
            ],
          ),
          if (_note != null)
            Padding(
              padding: const EdgeInsets.only(top: Space.xs),
              child: Text(
                _note!,
                style: TypeScale.of(context).caption.copyWith(
                  color: _noteIsError ? palette.danger : palette.textMuted,
                ),
              ),
            ),
          const SizedBox(height: Space.m),
          _ToggleRow(
            label: askEachTimeLabel,
            note: askEachTimeNote,
            value: secret.askEachTime,
            onChanged: _setting ? null : _askEachTime,
          ),
          const SizedBox(height: Space.m),
          ..._sites(context, palette),
          const SizedBox(height: Space.m),
          for (final grant in secret.grants)
            _GrantRow(secret: secret, grant: grant),
          const SizedBox(height: Space.s),
          Wrap(
            spacing: Space.s,
            runSpacing: Space.s,
            children: [
              Button(label: 'Give to…', onPressed: _give),
              // Only where it has sites to fill in on (#435).
              if (secret.sites.isNotEmpty)
                Button(
                  label: "Let Claktory's browser fill it in…",
                  onPressed: () => _give(fillOnly: true),
                ),
              Button(
                label: 'Edit…',
                onPressed: () => showModal(
                  context,
                  (context, close) => SecretForm(secret: secret, close: close),
                ),
              ),
              Button(
                label: 'Delete…',
                onPressed: () => showModal(
                  context,
                  (context, close) => _DeleteForm(secret: secret, close: close),
                ),
              ),
            ],
          ),
          if (uses != null && uses.isNotEmpty) ...[
            const SizedBox(height: Space.m),
            Text(
              'Recent use',
              style: TypeScale.of(context).caption.copyWith(
                color: palette.textFaint,
                fontWeight: FontWeight.w500,
              ),
            ),
            const SizedBox(height: Space.xs),
            for (final use in uses) _UseLine(use: use),
          ],
        ],
      ),
    );
  }
}

/// One agent a secret is given to: its character and name, how many of
/// its tasks hold it now, and Take back.
class _GrantRow extends StatelessWidget {
  const _GrantRow({required this.secret, required this.grant});

  final SecretInfo secret;
  final SecretGrant grant;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final agent = backend.workspace.agent(grant.agentId);
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.xs),
      child: Row(
        children: [
          if (agent != null) ...[
            AgentCharacter(agent: agent, size: 20),
            const SizedBox(width: Space.s - 2),
          ],
          Expanded(
            child: Text.rich(
              TextSpan(
                children: [
                  TextSpan(
                    text: _agentName(backend, grant.agentId),
                    style: TextStyle(color: palette.text),
                  ),
                  // The names it gets it under too, as its request asked.
                  if (grant.aliases.isNotEmpty)
                    TextSpan(
                      text: '  also as ${grant.aliases.keys.join(', ')}',
                      style: TypeScale.of(context).caption.copyWith(
                        color: palette.textMuted,
                        fontFamily: TextStyles.mono,
                      ),
                    ),
                  // For Claktory's browser to fill in on its sites, never
                  // for its commands or apps (#435).
                  if (grant.fillOnly)
                    TextSpan(
                      text: '  can fill it in on its sites only',
                      style: TypeScale.of(context).caption
                          .copyWith(color: palette.textMuted),
                    ),
                  if (grant.runningTasks > 0)
                    TextSpan(
                      text:
                          '  ${grant.runningTasks} running '
                          '${grant.runningTasks == 1 ? 'task' : 'tasks'} '
                          'using it',
                      style: TypeScale.of(context).caption
                          .copyWith(color: palette.textFaint),
                    ),
                ],
              ),
              style: TypeScale.of(context).body,
            ),
          ),
          Button(
            label: 'Take back',
            onPressed: () => showModal(
              context,
              (context, close) =>
                  TakeBackForm(secret: secret, grant: grant, close: close),
            ),
          ),
        ],
      ),
    );
  }
}

/// One use of a secret: when, by whom, and what.
class _UseLine extends StatelessWidget {
  const _UseLine({required this.use});

  final SecretUse use;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final backend = AppScope.of(context);
    final agent = backend.workspace.agent(use.agentId);
    final who = agent?.name ?? (use.agentId.isEmpty ? '' : use.agentId);
    final what = switch (use.kind) {
      'reveal' => use.detail.isEmpty ? 'Shown' : 'Shown on ${use.detail}',
      'grant' => 'Given to $who',
      'revoke' => 'Taken back from $who',
      // From a file on this computer (vault import): who asked, and what
      // was stored, its path's hidden characters shown as codes.
      'import' =>
        '${who.isEmpty ? 'Imported' : 'Imported, asked by $who'}'
            '${use.detail.isEmpty ? '' : ': ${importPath(use.detail)}'}',
      // An errand filled it in (#435): "filled into a password field on
      // https://shop.example".
      'fill' => switch (use.detail.lastIndexOf(' on ')) {
        -1 => 'Filled in by $who',
        final at => 'Filled in by $who on ${use.detail.substring(at + 4)}',
      },
      _ => use.detail.isEmpty ? '$who used it' : '$who: ${use.detail}',
    };
    return Text.rich(
      TextSpan(
        children: [
          TextSpan(
            text:
                '${logTime(DateTime.fromMillisecondsSinceEpoch(use.timeMs.toInt()))}  ',
            style: TextStyle(color: palette.textFaint),
          ),
          TextSpan(
            text: what,
            style: TextStyle(
              color: palette.textMuted,
              fontFamily: use.kind == 'use' && use.detail.isNotEmpty
                  ? TextStyles.mono
                  : null,
            ),
          ),
        ],
      ),
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: TypeScale.of(context).caption,
    );
  }
}

/// Puts [value] on the clipboard, and clears it after a minute if it still
/// holds it. On Windows it goes on as the secret clipboard copies, kept out
/// of the clipboard's history and the cloud clipboard; elsewhere, and where
/// that clipboard isn't there, as plain text. False when it couldn't be
/// copied safely, and then it isn't copied at all.
Future<bool> copySecret(String value) async {
  if (defaultTargetPlatform == TargetPlatform.windows) {
    final clipboard = secretClipboard;
    final int? token;
    try {
      token = await clipboard.copy(value, lasts: secretCopiedFor.inSeconds);
    } on PlatformException {
      return false;
    }
    if (token != null) {
      clearWhenDue(clipboard, token, secretCopiedFor);
      return true;
    }
  }
  await Clipboard.setData(ClipboardData(text: value));
  Timer(secretCopiedFor, () async {
    try {
      final now = await Clipboard.getData(Clipboard.kTextPlain);
      if (now?.text == value) {
        await Clipboard.setData(const ClipboardData(text: ''));
      }
    } catch (_) {
      // No clipboard to clear.
    }
  });
  return true;
}

/// Gives [secret] to [agent]; with [fillOnly], only for Claktory's browser
/// to fill in on its sites (#435).
Future<void> giveSecret(
  BuildContext context,
  SecretInfo secret,
  Agent agent, {
  bool fillOnly = false,
}) => AppScope.of(context).grantSecret(secret.id, agent.id, fillOnly: fillOnly);

/// "Take back AWS from June?", with stopping its tasks that use it.
class TakeBackForm extends StatefulWidget {
  const TakeBackForm({
    super.key,
    required this.secret,
    required this.grant,
    required this.close,
  });

  final SecretInfo secret;
  final SecretGrant grant;
  final VoidCallback close;

  @override
  State<TakeBackForm> createState() => _TakeBackFormState();
}

class _TakeBackFormState extends State<TakeBackForm> {
  var _stop = true;
  var _busy = false;
  String? _error;

  Future<void> _submit() async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await AppScope.of(context).revokeSecret(
        widget.secret.id,
        widget.grant.agentId,
        stopRunningTasks: widget.grant.runningTasks > 0 && _stop,
      );
      widget.close();
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = failure.message;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final name = _agentName(AppScope.of(context), widget.grant.agentId);
    final tasks = widget.grant.runningTasks;
    return FormFrame(
      title: 'Take back ${widget.secret.name} from $name?',
      // A fill-only grant never showed it a value.
      body: widget.grant.fillOnly
          ? "$name's browser can't fill it in from now on."
          : "$name can't use it from now on. It may still know a value it "
                'has used: to be sure, make a new key where it came from and '
                'update it here.',
      fields: [
        if (tasks > 0) ...[
          _ToggleRow(
            label:
                "Also stop $name's ${tasks == 1 ? 'task' : '$tasks tasks'} "
                'that ${tasks == 1 ? 'is' : 'are'} using it',
            value: _stop,
            onChanged: (value) => setState(() => _stop = value),
          ),
          const SizedBox(height: Space.l),
        ],
      ],
      error: _error,
      submitLabel: 'Take back',
      onSubmit: _busy ? null : _submit,
      onCancel: widget.close,
    );
  }
}

class _DeleteForm extends StatefulWidget {
  const _DeleteForm({required this.secret, required this.close});

  final SecretInfo secret;
  final VoidCallback close;

  @override
  State<_DeleteForm> createState() => _DeleteFormState();
}

class _DeleteFormState extends State<_DeleteForm> {
  var _busy = false;
  String? _error;

  Future<void> _submit() async {
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await AppScope.of(context).deleteSecret(widget.secret.id);
      widget.close();
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = failure.message;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) => FormFrame(
    title: 'Delete ${widget.secret.name}?',
    body: "Agents you gave it to can't use it anymore. This can't be undone.",
    fields: const [],
    error: _error,
    submitLabel: 'Delete',
    onSubmit: _busy ? null : _submit,
    onCancel: widget.close,
  );
}

/// Picks one of [agents].
class _AgentPicker extends StatelessWidget {
  const _AgentPicker({
    required this.title,
    required this.agents,
    required this.pick,
    required this.close,
    this.refusal,
  });

  final String title;
  final List<Agent> agents;

  /// Why an agent can't be picked, said under it, greyed; null when it can.
  final String? Function(Agent agent)? refusal;
  final ValueChanged<Agent> pick;
  final VoidCallback close;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return FormFrame(
      title: title,
      fields: [
        for (final agent in agents)
          if (refusal?.call(agent) case final why?)
            Semantics(
              label: '${agent.name}, $why',
              child: ExcludeSemantics(
                child: Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: Space.s,
                    vertical: Space.xs,
                  ),
                  child: Row(
                    children: [
                      Opacity(
                        opacity: 0.5,
                        child: AgentCharacter(agent: agent, size: 20),
                      ),
                      const SizedBox(width: Space.s),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              agent.name,
                              style: TypeScale.of(context).body
                                  .copyWith(color: palette.textFaint),
                            ),
                            Text(
                              why,
                              style: TypeScale.of(context).caption
                                  .copyWith(color: palette.textFaint),
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            )
          else
            Unselectable(
              child: Semantics(
                button: true,
                label: agent.name,
                child: Pressable(
                  onTap: () => pick(agent),
                  builder: (context, hovered) => Container(
                    height: 32,
                    padding: const EdgeInsets.symmetric(horizontal: Space.s),
                    decoration: BoxDecoration(
                      color: hovered ? palette.hover : null,
                      borderRadius: BorderRadius.circular(Radii.control),
                    ),
                    child: Row(
                      children: [
                        AgentCharacter(agent: agent, size: 20),
                        const SizedBox(width: Space.s),
                        Text(
                          agent.name,
                          style: TypeScale.of(context).body
                              .copyWith(color: palette.text),
                        ),
                        if (agent.role.isNotEmpty) ...[
                          const SizedBox(width: Space.s),
                          Text(
                            agent.role,
                            style: TypeScale.of(context).caption.copyWith(
                              fontSize: 11,
                              color: palette.textFaint,
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                ),
              ),
            ),
        const SizedBox(height: Space.l),
      ],
      error: null,
      submitLabel: 'Choose',
      onSubmit: null,
      onCancel: close,
    );
  }
}

/// A variable being typed into a form: its name, its value, and whether
/// it's kept as a file.
/// What a pasted value's shape says may be wrong with it, read from its
/// shape alone: the value never shows.
enum PastedShape {
  /// A whole `NAME=value` line, where most tools want only the value.
  wholeLine,

  /// Quotes round it, which most tools take as part of it.
  quoted,
}

final _wholeLine = RegExp(r'^([A-Z][A-Z0-9_]*)=(.+)$', dotAll: true);

/// [value]'s [PastedShape], if it has one.
PastedShape? pastedShape(String value) {
  if (_wholeLine.hasMatch(value)) return PastedShape.wholeLine;
  if (value.length >= 2 &&
      (value[0] == '"' || value[0] == "'") &&
      value[value.length - 1] == value[0]) {
    return PastedShape.quoted;
  }
  return null;
}

/// Whether [name] reads as an API key's, a token's, a secret's or a
/// password's: most tools want those themselves, not a file.
bool keyLikeName(String name) {
  final upper = name.trim().toUpperCase();
  return const ['_KEY', '_TOKEN', '_SECRET', '_PASSWORD'].any(upper.endsWith);
}

/// The notes under a value's field, checked as it changes: a whole
/// `NAME=value` line pasted (Keep only the value, which also fills an
/// empty [name] when it [namesItself]), quotes round it (Remove the
/// quotes), and, on [file], an API key's name saved as a file. None
/// stops it being added.
class ValueNotes extends StatelessWidget {
  const ValueNotes({
    super.key,
    required this.name,
    required this.value,
    required this.file,
    this.namesItself = false,
  });

  final TextEditingController name;
  final TextEditingController value;
  final bool file;
  final bool namesItself;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: Listenable.merge([name, value]),
    builder: (context, _) {
      final shape = file ? null : pastedShape(value.text);
      final asFile = file && keyLikeName(name.text);
      if (shape == null && !asFile) return const SizedBox.shrink();
      final palette = Palette.of(context);
      final type = TypeScale.of(context);
      final style = type.caption.copyWith(color: palette.textMuted);
      Widget note(List<InlineSpan> words, {Key? key, Button? fix}) => Container(
        key: key,
        margin: const EdgeInsets.only(top: Space.xs),
        padding: const EdgeInsets.all(Space.m),
        decoration: BoxDecoration(
          color: palette.hover,
          borderRadius: BorderRadius.circular(Radii.control),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text.rich(TextSpan(children: words), style: style),
            if (fix != null) ...[const SizedBox(height: Space.s), fix],
          ],
        ),
      );
      final line = _wholeLine.firstMatch(value.text);
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (shape == PastedShape.wholeLine && line != null)
            note(
              [
                const TextSpan(text: 'This looks like a whole line, '),
                TextSpan(
                  text: '${line.group(1)}=…',
                  style: style.copyWith(fontFamily: TextStyles.mono),
                ),
                const TextSpan(
                  text: '. Most tools want only what comes after the =.',
                ),
              ],
              key: const ValueKey('value-note-line'),
              fix: Button(
                label: 'Keep only the value',
                filled: true,
                onPressed: () {
                  if (namesItself && name.text.trim().isEmpty) {
                    name.text = line.group(1)!;
                  }
                  value.text = line.group(2)!;
                },
              ),
            ),
          if (shape == PastedShape.quoted)
            note(
              const [
                TextSpan(
                  text:
                      'The value is in quotes. Most tools want it without '
                      'them.',
                ),
              ],
              key: const ValueKey('value-note-quotes'),
              fix: Button(
                label: 'Remove the quotes',
                filled: true,
                onPressed: () =>
                    value.text = value.text.substring(1, value.text.length - 1),
              ),
            ),
          if (asFile)
            note(const [
              TextSpan(
                text:
                    'Most tools want an API key itself, not a file. Turn '
                    'this off unless the tool asks for a file.',
              ),
            ], key: const ValueKey('value-note-file')),
        ],
      );
    },
  );
}

class _VariableEdit {
  _VariableEdit({String name = '', this.file = false})
    : name = TextEditingController(text: name);

  final TextEditingController name;
  final value = TextEditingController();
  bool file;

  void dispose() {
    name.dispose();
    // Typed values go as soon as the form does.
    value.clear();
    value.dispose();
  }
}

/// Adding a secret, or editing one ([secret]): its name, description and
/// variables with their values. Editing keeps the values unless they're
/// all entered again.
class SecretForm extends StatefulWidget {
  const SecretForm({super.key, this.secret, required this.close});

  final SecretInfo? secret;
  final VoidCallback close;

  @override
  State<SecretForm> createState() => _SecretFormState();
}

class _SecretFormState extends State<SecretForm> {
  late final _name = TextEditingController(text: widget.secret?.name ?? '');
  late final _description = TextEditingController(
    text: widget.secret?.description ?? '',
  );
  late final List<_VariableEdit> _variables = [
    for (final variable in widget.secret?.variables ?? <SecretVariable>[])
      _VariableEdit(name: variable.name, file: variable.file),
    if (widget.secret == null) _VariableEdit(),
  ];
  var _askEachTime = false;
  var _busy = false;
  String? _error;

  /// Where Claktory's browser may fill it in (#435), one per line; on its
  /// row once it's made.
  final _sites = TextEditingController();

  @override
  void dispose() {
    _sites.dispose();
    _name.dispose();
    _description.dispose();
    for (final variable in _variables) {
      variable.dispose();
    }
    super.dispose();
  }

  /// A connection or a secret made from one: its values are Claktory's to
  /// keep, so only its name and description change here.
  bool get _named =>
      widget.secret?.hasConnection() == true ||
      widget.secret?.hasExport() == true;

  Future<void> _submit() async {
    final editing = widget.secret;
    final name = _name.text.trim();
    if (name.isEmpty) {
      setState(() => _error = 'Give it a name.');
      return;
    }
    final typed = _variables.where((v) => v.value.text.isNotEmpty).length;
    final replace = !_named && (editing == null || typed > 0);
    if (replace) {
      if (_variables.isEmpty ||
          _variables.any((v) => v.name.text.trim().isEmpty)) {
        setState(() => _error = 'Give each value a variable name.');
        return;
      }
      if (typed < _variables.length) {
        setState(
          () => _error = editing == null
              ? 'Enter a value for each variable.'
              : 'To change the values, enter them all.',
        );
        return;
      }
    }
    final entries = replace
        ? [
            for (final variable in _variables)
              SecretEntry(
                variable: variable.name.text.trim(),
                value: variable.value.text,
                file: variable.file,
              ),
          ]
        : <SecretEntry>[];
    setState(() {
      _busy = true;
      _error = null;
    });
    final backend = AppScope.of(context);
    try {
      if (editing == null) {
        await backend.createSecret(
          name,
          _description.text.trim(),
          entries,
          askEachTime: _askEachTime,
          sites: [
            for (final site in _sites.text.split(RegExp(r'[\s,]+')))
              if (site.isNotEmpty) site,
          ],
        );
      } else {
        await backend.updateSecret(
          editing.id,
          name,
          _description.text.trim(),
          entries,
        );
      }
      widget.close();
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = failure.message;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final editing = widget.secret;
    return FormFrame(
      title: editing == null ? 'Add a secret' : 'Edit ${editing.name}',
      fields: [
        Field(
          label: 'Name',
          note: 'Agents ask for it by this name.',
          child: TextField(
            controller: _name,
            placeholder: 'Cloudflare',
            kind: InputKind.text,
            autofocus: editing == null,
          ),
        ),
        Field(
          label: secretGrantsLabel,
          note: secretGrantsNote,
          child: TextField(
            controller: _description,
            placeholder: secretGrantsExample,
            kind: InputKind.multiline,
            maxLines: 3,
            minLines: 1,
          ),
        ),
        if (!_named) ..._values(palette, editing),
        // Once it's made, its row has the switch.
        if (editing == null) ...[
          const SizedBox(height: Space.m),
          _ToggleRow(
            label: askEachTimeLabel,
            note: askEachTimeNote,
            value: _askEachTime,
            onChanged: (on) => setState(() => _askEachTime = on),
          ),
          const SizedBox(height: Space.m),
          Field(
            label: 'Sites (optional)',
            note:
                "Where Claktory's browser may fill it in, one per line. "
                'Each is an exact https:// address.',
            child: TextField(
              controller: _sites,
              placeholder: 'https://shop.example',
              kind: InputKind.multiline,
              maxLines: 4,
              minLines: 1,
            ),
          ),
        ],
        const SizedBox(height: Space.l),
      ],
      error: _error,
      submitLabel: editing == null ? 'Add' : 'Save',
      onSubmit: _busy ? null : _submit,
      onCancel: widget.close,
    );
  }

  List<Widget> _values(Palette palette, SecretInfo? editing) => [
    Text(
      'Values',
      style: TypeScale.of(context).caption
          .copyWith(color: palette.textMuted, fontWeight: FontWeight.w500),
    ),
    if (editing != null)
      Text(
        'Leave the values empty to keep them. To change one, enter them '
        'all.',
        style: TypeScale.of(context).caption.copyWith(color: palette.textFaint),
      ),
    const SizedBox(height: Space.xs + 2),
    for (final (index, variable) in _variables.indexed)
      _VariableFields(
        key: ObjectKey(variable),
        variable: variable,
        onChanged: () => setState(() {}),
        onRemove: _variables.length > 1
            ? () => setState(() => _variables.removeAt(index).dispose())
            : null,
      ),
    Align(
      alignment: Alignment.centerLeft,
      child: Button(
        label: 'Add another value',
        onPressed: () => setState(() => _variables.add(_VariableEdit())),
      ),
    ),
  ];
}

class _VariableFields extends StatelessWidget {
  const _VariableFields({
    super.key,
    required this.variable,
    required this.onChanged,
    this.onRemove,
  });

  final _VariableEdit variable;
  final VoidCallback onChanged;
  final VoidCallback? onRemove;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.m),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(
                child: TextField(
                  controller: variable.name,
                  placeholder: 'CLOUDFLARE_API_TOKEN',
                  autocorrect: false,
                  textCapitalization: TextCapitalization.characters,
                ),
              ),
              if (onRemove != null) ...[
                const SizedBox(width: Space.xs),
                GlyphButton(
                  label: 'Remove ${variable.name.text}',
                  active: false,
                  onTap: onRemove!,
                  glyph: (color) => CloseGlyph(color: color),
                ),
              ],
            ],
          ),
          const SizedBox(height: Space.xs),
          variable.file
              ? TextField(
                  controller: variable.value,
                  placeholder: 'Paste the file’s contents',
                  kind: InputKind.multiline,
                  autocorrect: false,
                  textCapitalization: TextCapitalization.none,
                  maxLines: 6,
                  minLines: 3,
                )
              : TextField(
                  controller: variable.value,
                  placeholder: 'Paste the value',
                  kind: InputKind.secret,
                ),
          if (!variable.file)
            ValueNotes(
              name: variable.name,
              value: variable.value,
              file: false,
              namesItself: true,
            ),
          const SizedBox(height: Space.xs),
          _ToggleRow(
            label: 'Save as a file',
            note:
                'For tools that need a file, such as a key file. The variable '
                'holds the file’s path.',
            value: variable.file,
            onChanged: (value) {
              variable.file = value;
              onChanged();
            },
          ),
          if (variable.file)
            ValueNotes(name: variable.name, value: variable.value, file: true),
          Container(
            margin: const EdgeInsets.only(top: Space.s),
            height: 1,
            color: palette.hairline,
          ),
        ],
      ),
    );
  }
}

/// Pasting a .env file: Preview lists its variables (never the values)
/// and what's wrong, then they become one secret or one each.
class EnvForm extends StatefulWidget {
  const EnvForm({super.key, required this.close});

  final VoidCallback close;

  @override
  State<EnvForm> createState() => _EnvFormState();
}

class _EnvFormState extends State<EnvForm> {
  final _text = TextEditingController();
  final _name = TextEditingController();
  final _description = TextEditingController();

  /// What was pasted, held only until it's added or the form closes.
  String? _pasted;
  EnvPreview? _preview;
  var _each = false;
  var _busy = false;
  String? _error;

  @override
  void dispose() {
    _pasted = null;
    _text.clear();
    _text.dispose();
    _name.dispose();
    _description.dispose();
    super.dispose();
  }

  Future<void> _previewIt() async {
    final text = _text.text;
    if (text.trim().isEmpty) return;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final preview = await AppScope.of(context).previewEnv(text);
      if (!mounted) return;
      setState(() {
        _busy = false;
        _pasted = text;
        _preview = preview;
        _text.clear();
        if (_name.text.isEmpty) {
          _name.text = suggestSecretName([
            for (final variable in preview.variables) variable.name,
          ]);
        }
      });
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = failure.message;
        });
      }
    }
  }

  Future<void> _add() async {
    final pasted = _pasted;
    if (pasted == null) return;
    if (!_each && _name.text.trim().isEmpty) {
      setState(() => _error = 'Give it a name.');
      return;
    }
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await AppScope.of(context).importEnv(
        pasted,
        _name.text.trim(),
        _description.text.trim(),
        onePerVariable: _each,
      );
      _pasted = null;
      widget.close();
    } on RequestFailure catch (failure) {
      if (mounted) {
        setState(() {
          _busy = false;
          _error = failure.message;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final preview = _preview;
    if (preview == null) {
      return FormFrame(
        title: 'Paste a .env file',
        body:
            "Claktory reads the names and values. The values aren't shown "
            'back.',
        fields: [
          TextField(
            controller: _text,
            placeholder: 'Paste here',
            kind: InputKind.multiline,
            autocorrect: false,
            textCapitalization: TextCapitalization.none,
            maxLines: 8,
            minLines: 8,
            autofocus: true,
          ),
          const SizedBox(height: Space.l),
        ],
        error: _error,
        submitLabel: 'Preview',
        onSubmit: _busy ? null : _previewIt,
        onCancel: widget.close,
      );
    }
    final names = [for (final variable in preview.variables) variable.name];
    return FormFrame(
      title: 'Paste a .env file',
      body: names.isEmpty
          ? 'Found no values.'
          : 'Found ${names.length} ${names.length == 1 ? 'value' : 'values'}.',
      fields: [
        for (final name in names)
          Text(
            name,
            style: TypeScale.of(context).body
                .copyWith(fontFamily: TextStyles.mono, color: palette.text),
          ),
        for (final warning in preview.warnings)
          Text(
            warning,
            style: TypeScale.of(context).caption
                .copyWith(color: palette.danger),
          ),
        const SizedBox(height: Space.l),
        if (names.length > 1)
          Field(
            label: 'Keep them',
            child: Select<bool>(
              value: _each,
              options: const [
                SelectOption(false, 'Together, as one secret'),
                SelectOption(true, 'As a secret for each'),
              ],
              onChanged: (value) => setState(() => _each = value),
            ),
          ),
        if (!_each || names.length == 1) ...[
          Field(
            label: 'Name',
            note: 'Agents ask for it by this name.',
            child: TextField(
              controller: _name,
              placeholder: 'Cloudflare',
              kind: InputKind.text,
            ),
          ),
          Field(
            label: secretGrantsLabel,
            note: secretGrantsNote,
            child: TextField(
              controller: _description,
              placeholder: secretGrantsExample,
              kind: InputKind.multiline,
              maxLines: 3,
              minLines: 1,
            ),
          ),
        ],
      ],
      error: _error,
      submitLabel: 'Add',
      onSubmit: _busy || names.isEmpty ? null : _add,
      onCancel: widget.close,
    );
  }
}

/// A name for the secret holding [variables]: their common first word
/// ("AWS_ACCESS_KEY_ID", "AWS_REGION" → "AWS"; "CLOUDFLARE_API_TOKEN" →
/// "Cloudflare"), or '' when they share none.
String suggestSecretName(List<String> variables) {
  if (variables.isEmpty) return '';
  final first = {for (final variable in variables) variable.split('_').first};
  if (first.length != 1) return '';
  final word = first.single;
  if (word.isEmpty) return '';
  // Short ones are acronyms, kept as they are.
  if (word.length <= 3) return word.toUpperCase();
  return word[0].toUpperCase() + word.substring(1).toLowerCase();
}

/// In an agent's settings, under the Secrets extension: the secrets it has,
/// so it's clear there too (they're given and taken back under Secrets).
class AgentSecretsSummary extends StatelessWidget {
  const AgentSecretsSummary({super.key, required this.agentId});

  final String agentId;

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.workspace,
      builder: (context, _) {
        final palette = Palette.of(context);
        final names = [
          for (final secret in _vault(backend).secrets)
            if (secret.grants.any((grant) => grant.agentId == agentId))
              secret.name,
        ];
        return Text(
          agentSecretsSummary(names),
          style: TypeScale.of(context).caption
              .copyWith(color: palette.textMuted),
        );
      },
    );
  }
}

/// "Has AWS and Cloudflare.", "Has no secrets yet."
String agentSecretsSummary(List<String> names) {
  if (names.isEmpty) return 'Has no secrets yet.';
  final shown = names.length <= 3
      ? names
      : [...names.take(2), '${names.length - 2} more'];
  final listed = shown.length == 1
      ? shown.single
      : '${shown.take(shown.length - 1).join(', ')} and ${shown.last}';
  return 'Has $listed.';
}

/// In an agent's settings: a toggle for each secret, on while it's given
/// to the agent. Taking back confirms.
/// While the agent is limited to a pipe (Agent.quarantined) its secrets
/// don't work: the toggles are greyed and take no taps (its settings say
/// why, above them). While it runs errands (Agent.contained) each one it
/// has says under it what it can still do with it.
class AgentSecretsField extends StatefulWidget {
  const AgentSecretsField({super.key, required this.agent});

  final Agent agent;

  @override
  State<AgentSecretsField> createState() => _AgentSecretsFieldState();
}

class _AgentSecretsFieldState extends State<AgentSecretsField> {
  String? _error;

  Future<void> _set(SecretInfo secret, bool on) async {
    setState(() => _error = null);
    final grant = [
      for (final grant in secret.grants)
        if (grant.agentId == widget.agent.id) grant,
    ];
    try {
      if (on) {
        await giveSecret(context, secret, widget.agent);
      } else if (grant.isNotEmpty) {
        await showModal(
          context,
          (context, close) =>
              TakeBackForm(secret: secret, grant: grant.first, close: close),
        );
      }
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
    }
  }

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.workspace,
      builder: (context, _) {
        final palette = Palette.of(context);
        final vault = _vault(backend);
        return Field(
          label: 'Secrets',
          note: vault.secrets.isEmpty
              ? null
              : 'Secrets this agent can use. It never sees their values.',
          child: vault.secrets.isEmpty
              ? Text(
                  'None yet. When this agent needs one, it sends you a '
                  'request.',
                  style: TypeScale.of(context).caption
                      .copyWith(color: palette.textFaint),
                )
              : Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (final secret in vault.secrets)
                      Padding(
                        padding: const EdgeInsets.only(bottom: Space.s),
                        child: _ToggleRow(
                          label: secret.name,
                          note: secret.description.isEmpty
                              ? null
                              : secret.description,
                          value: secret.grants.any(
                            (grant) => grant.agentId == widget.agent.id,
                          ),
                          // The backend's warnings that name it, such as
                          // what it can still do with it while it runs
                          // errands (Ghiaccio 50734, 51137): the grant
                          // stays, and comes back whole once it stops. Not
                          // while it's limited to a pipe, which its
                          // settings say once, above.
                          limits: widget.agent.quarantined
                              ? const []
                              : [
                                  for (final warning in secret.warnings)
                                    if (_names(warning, widget.agent.name))
                                      warning,
                                ],
                          // Off while it's limited to a pipe, which its
                          // settings say above: nothing to change here.
                          onChanged:
                              widget.agent.quarantined ||
                                  widget.agent.readsReports
                              ? null
                              : (value) => _set(secret, value),
                        ),
                      ),
                    if (_error != null)
                      Text(
                        _error!,
                        style: TypeScale.of(context).caption
                            .copyWith(color: palette.danger),
                      ),
                  ],
                ),
        );
      },
    );
  }
}

/// Whether [warning] names [name] as a whole word ("While June runs
/// errands, …", "A grant to June was changed …").
bool _names(String warning, String name) =>
    name.isNotEmpty &&
    RegExp('(^|\\W)${RegExp.escape(name)}(\\W|\$)').hasMatch(warning);

/// The Secrets extension's panel beside an agent: the secrets it has, from
/// the vault the backend sends with the workspace (the extension has no
/// view of its own), each with what it's for, its variables and when it
/// was given, to take back; and giving it another.
class AgentSecretsPanel extends StatelessWidget {
  const AgentSecretsPanel({super.key, required this.agentId, this.now});

  final String agentId;

  /// What "now" is for ages; the clock's time unless given.
  final DateTime? now;

  @override
  Widget build(BuildContext context) {
    final backend = AppScope.of(context);
    return ListenableBuilder(
      listenable: backend.workspace,
      builder: (context, _) {
        final palette = Palette.of(context);
        final vault = _vault(backend);
        final agent = backend.workspace.agent(agentId);
        final given = [
          for (final secret in vault.secrets)
            for (final grant in secret.grants)
              if (grant.agentId == agentId) (secret: secret, grant: grant),
        ];
        final others = [
          for (final secret in vault.secrets)
            if (!secret.hasConnection() &&
                !secret.grants.any((grant) => grant.agentId == agentId))
              secret,
        ];
        return ListView(
          padding: const EdgeInsets.fromLTRB(
            Space.l,
            Space.m,
            Space.l,
            Space.l,
          ),
          children: [
            // Unlocked here, as in Settings, rather than sent there (Lucy's
            // Settings spec §5).
            if (vault.exists && !vault.unlocked) ...[
              _Locked(
                account: backend.workspace.workspace.hasAccount()
                    ? backend.workspace.workspace.account
                    : null,
                why: vault.lockedWhy,
              ),
              const SizedBox(height: Space.m),
            ],
            if (given.isEmpty)
              Text(
                '${agent?.name ?? agentId} has no secrets yet.',
                style: TypeScale.of(context).body
                    .copyWith(color: palette.textFaint),
              )
            else
              for (final (:secret, :grant) in given)
                _GivenSecret(
                  key: ValueKey(secret.id),
                  secret: secret,
                  grant: grant,
                  now: now ?? DateTime.now(),
                ),
            if (agent != null && others.isNotEmpty) ...[
              const SizedBox(height: Space.s),
              Align(
                alignment: Alignment.centerLeft,
                child: Button(
                  label: 'Give a secret…',
                  onPressed: () => showModal(
                    context,
                    (context, close) => _SecretPicker(
                      title: 'Give a secret to ${agent.name}',
                      secrets: others,
                      pick: (secret) {
                        close();
                        fireAndLog(backend.grantSecret(secret.id, agent.id));
                      },
                      close: close,
                    ),
                  ),
                ),
              ),
            ],
            const SizedBox(height: Space.l),
            Text(
              '${agent?.name ?? agentId} uses them without ever seeing their '
              'values.',
              style: TypeScale.of(context).caption
                  .copyWith(color: palette.textFaint),
            ),
          ],
        );
      },
    );
  }
}

/// One secret an agent has, in its Secrets panel: its name, what it's for,
/// its variables, when it was given and last used by the agent, and Take
/// back.
class _GivenSecret extends StatelessWidget {
  const _GivenSecret({
    super.key,
    required this.secret,
    required this.grant,
    required this.now,
  });

  final SecretInfo secret;
  final SecretGrant grant;
  final DateTime now;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final tasks = grant.runningTasks;
    final when = [
      if (grant.grantedMs > 0)
        'Given ${formatAge(grant.grantedMs.toInt(), now)}',
      if (secret.lastUsedBy == grant.agentId && secret.lastUsedMs > 0)
        'Last used ${formatAge(secret.lastUsedMs.toInt(), now)}',
      if (tasks > 0) 'Used by $tasks running ${tasks == 1 ? 'task' : 'tasks'}',
      // Only for Claktory's browser, on its sites (#435).
      if (grant.fillOnly)
        secret.sites.isEmpty
            ? 'Fill in only, on no site yet'
            : 'Fill in only, on ${secret.sites.join(', ')}',
    ].join(' · ');
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.m),
      child: Builder(
        builder: (context) {
          final about = Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(
                secret.name,
                style: TypeScale.of(context).label
                    .copyWith(color: palette.text),
              ),
              if (secret.description.isNotEmpty)
                Text(
                  secret.description,
                  style: TypeScale.of(context).caption
                      .copyWith(color: palette.textMuted),
                ),
              if (secret.variables.isNotEmpty)
                Text(
                  [
                    for (final variable in secret.variables) variable.name,
                    // The names it gets it under too, as it asked.
                    for (final alias in grant.aliases.keys) 'also as $alias',
                  ].join(', '),
                  style: TypeScale.of(context).code.copyWith(
                    fontSize: isPhoneLayout(context) ? null : 11,
                    color: palette.textMuted,
                  ),
                ),
              if (when.isNotEmpty)
                Text(
                  when,
                  style: TypeScale.of(context).caption
                      .copyWith(color: palette.textFaint),
                ),
            ],
          );
          final takeBack = Button(
            label: 'Take back',
            onPressed: () => showModal(
              context,
              (context, close) =>
                  TakeBackForm(secret: secret, grant: grant, close: close),
            ),
          );
          // At the largest text on a phone, Take back goes under it.
          if (isPhoneLayout(context) && largeText(context)) {
            return Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                about,
                const SizedBox(height: Space.s),
                takeBack,
              ],
            );
          }
          return Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(child: about),
              const SizedBox(width: Space.s),
              takeBack,
            ],
          );
        },
      ),
    );
  }
}

/// Picks one of [secrets].
class _SecretPicker extends StatelessWidget {
  const _SecretPicker({
    required this.title,
    required this.secrets,
    required this.pick,
    required this.close,
  });

  final String title;
  final List<SecretInfo> secrets;
  final ValueChanged<SecretInfo> pick;
  final VoidCallback close;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return FormFrame(
      title: title,
      fields: [
        for (final secret in secrets)
          Unselectable(
            child: Semantics(
              button: true,
              label: secret.name,
              child: Pressable(
                onTap: () => pick(secret),
                builder: (context, hovered) => Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: Space.s,
                    vertical: Space.xs + 2,
                  ),
                  decoration: BoxDecoration(
                    color: hovered ? palette.hover : null,
                    borderRadius: BorderRadius.circular(Radii.control),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Text(
                        secret.name,
                        style: TypeScale.of(context).body
                            .copyWith(color: palette.text),
                      ),
                      if (secret.description.isNotEmpty)
                        Text(
                          secret.description,
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                          style: TypeScale.of(context).caption
                              .copyWith(color: palette.textFaint),
                        ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        const SizedBox(height: Space.l),
      ],
      error: null,
      submitLabel: 'Choose',
      onSubmit: null,
      onCancel: close,
    );
  }
}

/// Words too common in secrets' names to say two are the same.
const _commonWords = {
  'api',
  'key',
  'keys',
  'token',
  'tokens',
  'secret',
  'secrets',
  'access',
  'id',
  'the',
  'for',
  'and',
  'account',
  'credentials',
  'password',
};

/// The person's secret that looks like the one [wanted] describes, if any:
/// one with a name word in common (Cloudflare DNS for "Cloudflare token"),
/// or with every variable it asks for. The card picks it to start with.
SecretInfo? closestSecret(NewSecret wanted, List<SecretInfo> secrets) {
  Set<String> words(String name) => {
    for (final word in name.toLowerCase().split(RegExp('[^a-z0-9]+')))
      if (word.length > 1 && !_commonWords.contains(word)) word,
  };
  final asked = words(wanted.name);
  final variables = {for (final variable in wanted.variables) variable.name};
  for (final secret in secrets) {
    if (secret.name.toLowerCase() == wanted.name.toLowerCase()) return secret;
  }
  for (final secret in secrets) {
    if (words(secret.name).intersection(asked).isNotEmpty) return secret;
  }
  for (final secret in secrets) {
    final has = {for (final variable in secret.variables) variable.name};
    if (variables.isNotEmpty && has.containsAll(variables)) return secret;
  }
  return null;
}

/// Why the secret chosen for [agent]'s request may not be the one it
/// needs: it sets [sets], and of the names [asked] for, not all. With
/// none matching, a check that it's the right one.
String mismatchLine({
  required String agent,
  required List<String> asked,
  required List<String> sets,
}) {
  final missing = [
    for (final name in asked)
      if (!sets.contains(name)) name,
  ];
  final check = "Check it's the one $agent needs.";
  // Some match: only what it leaves out.
  if (missing.length < asked.length) {
    return "This secret doesn't set ${_or(missing)}.";
  }
  if (missing.length == 1) {
    return 'This secret sets ${_and(sets)}, not ${missing.single}. $check';
  }
  return "This secret doesn't set ${_or(missing)}. $check";
}

String _or(List<String> names) => _joined(names, 'or');
String _and(List<String> names) => _joined(names, 'and');
String _joined(List<String> names, String last) => names.length < 2
    ? names.join()
    : '${names.sublist(0, names.length - 1).join(', ')} $last ${names.last}';

/// What a waiting request asks of the person, in a line (Needs you):
/// [shownIn] is whose conversation shows it, the admin agent's for the
/// secret it collects.
String secretRequestSummary(
  SecretRequest request,
  Workspace workspace, {
  String? shownIn,
}) {
  final name = request.newSecret.name.isNotEmpty
      ? request.newSecret.name
      : request.secretName;
  if (request.signup) {
    return 'Asks to make an account on ${loginSite(request)}';
  }
  if (request.login) {
    return request.fittingSecretId.isNotEmpty
        ? 'Asks to use your ${request.fittingSecretName} on '
              '${loginSite(request)}'
        : 'Asks to sign in to ${loginSite(request)}';
  }
  if (request.collecting &&
      request.adminAgentId.isNotEmpty &&
      shownIn == request.adminAgentId &&
      shownIn != request.agentId) {
    final asker =
        [
          for (final agent in workspace.agents)
            if (agent.id == request.agentId) agent.name,
        ].firstOrNull ??
        request.agentId;
    return 'Asks you to add a secret for $asker: $name';
  }
  if (request.generate.isNotEmpty) return 'Asks for ${keyKind(request)}';
  if (request.imports.isNotEmpty) {
    return 'Asks to import ${importKind(request)}';
  }
  // Approved with an admin agent finding it; handed back to the person
  // (its admin cleared or deleted), it asks them again, as its card does.
  if (request.state == SecretRequestState.SECRET_REQUEST_STATE_APPROVED &&
      request.adminAgentId.isNotEmpty) {
    final admin = [
      for (final agent in workspace.agents)
        if (agent.id == request.adminAgentId) agent.name,
    ].firstOrNull;
    return 'With ${admin ?? 'the admin agent'}: $name';
  }
  if (request.adminAgentId.isNotEmpty && request.secretId.isEmpty) {
    return 'Needs a secret: $name';
  }
  return request.secretName.isNotEmpty
      ? 'Asks for ${request.secretName}'
      : 'Asks for a secret: $name';
}

/// Approved first, the admin agent may have given it.
bool _byAdmin(SecretRequest request) =>
    request.generate.isEmpty &&
    request.approvedMs > 0 &&
    request.state == SecretRequestState.SECRET_REQUEST_STATE_GRANTED;

/// How a decided request ended, in the words its card, its Needs you row
/// and History share (Lucy's §8): "Gave Hetzner", "Added and gave
/// Throwaway Google account", "Generated build-box deploy", "Imported,
/// given to Risotto", "Dismissed"… [agent] is the asking agent's name;
/// [collected]: shown in the admin agent's conversation, the secret it
/// collected ("Gave it to June").
String secretOutcome(
  SecretRequest request, {
  required String agent,
  bool collected = false,
}) {
  final given = request.givenSecretName.isNotEmpty
      ? request.givenSecretName
      : request.secretName.isNotEmpty
      ? request.secretName
      : request.newSecret.name;
  final imports = request.imports.isNotEmpty;
  final held = request.fittingSecretName.isNotEmpty
      ? request.fittingSecretName
      : given;
  return switch (request.state) {
    SecretRequestState.SECRET_REQUEST_STATE_WITHDRAWN => 'Withdrawn',
    SecretRequestState.SECRET_REQUEST_STATE_EXPIRED => 'Expired',
    // Answered with words alone (#370), on older cards.
    SecretRequestState.SECRET_REQUEST_STATE_DISMISSED when request.replied =>
      'Replied',
    SecretRequestState.SECRET_REQUEST_STATE_DISMISSED
        when request.askedWhatFailed =>
      'Asked $agent what failed with $held',
    SecretRequestState.SECRET_REQUEST_STATE_DISMISSED => 'Dismissed',
    _ when request.login => _loginOutcome(request, given),
    _ when request.replaced => 'Replaced $given and gave it to $agent',
    // Made, to no one as it asked.
    SecretRequestState.SECRET_REQUEST_STATE_GENERATED =>
      imports
          ? 'Imported, given to no one'
          : 'Generated $given, given to no one',
    _ when imports => 'Imported, given to $agent',
    _ when request.generate.isNotEmpty => 'Generated $given',
    _ when collected => 'Gave it to $agent',
    _ when _byAdmin(request) => '$agent got $given',
    _ when request.added => 'Added and gave $given',
    _ => 'Gave $given',
  };
}

String loginSite(SecretRequest request) {
  if (request.loginSite.isNotEmpty) return request.loginSite;
  final host = request.sites.isEmpty
      ? ''
      : Uri.tryParse(request.sites.first)?.host ?? '';
  return host.isNotEmpty ? host : 'the site';
}

/// One of the person's own logins (Use it) isn't "saved".
String _loginOutcome(SecretRequest request, String given) {
  final site = loginSite(request);
  if (request.signup) return _signupOutcome(request, site, given);
  final saved = request.added && given.isNotEmpty;
  return switch (request.loginOutcome) {
    SecretLoginOutcome.SECRET_LOGIN_OUTCOME_SIGNING_IN =>
      'Signing in to $site…',
    SecretLoginOutcome.SECRET_LOGIN_OUTCOME_SIGNED_IN =>
      saved ? 'Signed in to $site · Saved as $given' : 'Signed in to $site',
    SecretLoginOutcome.SECRET_LOGIN_OUTCOME_CODE_NEXT =>
      saved
          ? 'Saved as $given. $site asks for a code next.'
          : '$site asks for a code next.',
    _ => saved ? 'Saved as $given' : 'Gave $given',
  };
}

/// A signup approved: the login Claktory saved is always new or the same
/// one's new values, and how sending the site's form went.
String _signupOutcome(SecretRequest request, String site, String given) {
  final saved = given.isEmpty ? 'Saved' : 'Saved as $given';
  return switch (request.loginOutcome) {
    SecretLoginOutcome.SECRET_LOGIN_OUTCOME_SIGNING_IN =>
      'Signing up on $site…',
    SecretLoginOutcome.SECRET_LOGIN_OUTCOME_SIGNED_IN =>
      given.isEmpty
          ? 'Account made on $site'
          : 'Account made on $site · Saved as $given',
    SecretLoginOutcome.SECRET_LOGIN_OUTCOME_CODE_NEXT =>
      '$saved. $site asks for a code next.',
    _ => "$saved. It's not clear whether $site made the account.",
  };
}

/// Whether the agent's link (SecretRequest.link) can be offered: https,
/// and going where its button says, the backend's ASCII host (Fugo).
bool opensLink(SecretRequest request) {
  final uri = Uri.tryParse(request.link);
  return uri != null &&
      uri.scheme == 'https' &&
      request.linkHost.isNotEmpty &&
      uri.host == request.linkHost;
}

/// What the admin agent's taking on a request waits for (#360 K5): its
/// usage limits ("Rivet is waiting for your Claude usage to reset at
/// 18:00."), what it's doing now, or nothing (it's finding it).
String adminWaitLine(SecretRequest request, Agent? admin, String adminName) {
  if (request.collecting) {
    return "$adminName couldn't find it and asked you to add it.";
  }
  if (admin != null && admin.usageWait.isNotEmpty) {
    final line = usageWaitLine(admin);
    final said = line.startsWith('Waiting ')
        ? '$adminName is waiting ${line.substring('Waiting '.length)}'
        : '$adminName: $line';
    return said.endsWith('.') ? said : '$said.';
  }
  if (admin != null && atWork(admin)) {
    return "$adminName will do this when it finishes what it's doing.";
  }
  return '$adminName is looking through your secrets.';
}

/// What Ask Rivet does, said beside it.
String askAdminLine(String admin, String agent) =>
    '$admin finds it in your secrets and tells you which one it gave $agent.';

/// That nothing in the vault has the name asked for or sets the variables
/// asked for.
String noneFitsLine(List<String> variables) => variables.isEmpty
    ? 'None of your secrets has this name.'
    : 'None of your secrets has this name or sets ${_and(variables)}.';

/// [secrets] for a person choosing one for [wanted]: those like it first
/// (by name, description and the variables asked for), the closest first,
/// then the rest, the most recently given first. With [query], only those
/// whose name, description or variables hold every word of it.
List<SecretInfo> secretsToChoose(
  NewSecret wanted,
  List<SecretInfo> secrets, {
  String query = '',
}) {
  Set<String> words(String text) => _nameWords(text);
  final likeness = _likeness(wanted);

  int lastGiven(SecretInfo secret) => [
    secret.lastUsedMs.toInt(),
    for (final grant in secret.grants) grant.grantedMs.toInt(),
  ].fold(0, (latest, ms) => ms > latest ? ms : latest);

  final typed = words(query);
  bool found(SecretInfo secret) {
    if (typed.isEmpty) return true;
    final text = [
      secret.name,
      secret.description,
      for (final variable in secret.variables) variable.name,
    ].join(' ').toLowerCase();
    return typed.every(text.contains);
  }

  final scored = [
    for (final secret in secrets)
      if (found(secret)) (secret: secret, like: likeness(secret)),
  ];
  scored.sort((a, b) {
    if (a.like != b.like) return b.like.compareTo(a.like);
    return lastGiven(b.secret).compareTo(lastGiven(a.secret));
  });
  return [for (final entry in scored) entry.secret];
}

/// The few of [secrets] most like the one [wanted] describes, the closest
/// first: Closest matches, on a card where the person gives one of theirs.
/// None when nothing has a word or a variable in common with it.
List<SecretInfo> closestMatches(
  NewSecret wanted,
  List<SecretInfo> secrets, {
  int count = 3,
}) {
  final likeness = _likeness(wanted);
  return secretsToChoose(
    wanted,
    secrets,
  ).takeWhile((secret) => likeness(secret) > 0).take(count).toList();
}

Set<String> _nameWords(String text) => {
  for (final word in text.toLowerCase().split(RegExp('[^a-z0-9]+')))
    if (word.length > 1 && !_commonWords.contains(word)) word,
};

/// How like the secret [wanted] describes one of the person's is: by
/// name, the variables it sets and its description; 0 for nothing in
/// common. Between two alike, the one whose name is the same kind (a
/// token for a token, a key for a key) comes first.
int Function(SecretInfo) _likeness(NewSecret wanted) {
  final asked = _nameWords(wanted.name);
  final about = _nameWords(wanted.description);
  final kind = _kindWords(wanted.name);
  final variables = {for (final variable in wanted.variables) variable.name};
  return (secret) {
    if (secret.name.toLowerCase() == wanted.name.toLowerCase()) return 10000;
    final name = _nameWords(secret.name);
    final description = _nameWords(secret.description);
    final sets = {for (final variable in secret.variables) variable.name};
    final like =
        name.intersection(asked).length * 20 +
        sets.intersection(variables).length * 15 +
        name.intersection(about).length * 5 +
        description.intersection(asked.union(about)).length * 2;
    return like == 0
        ? 0
        : like * 10 + _kindWords(secret.name).intersection(kind).length;
  };
}

/// The words in [text] that say what kind of secret it is ("token", "key"),
/// too common to say two are the same one.
Set<String> _kindWords(String text) => {
  for (final word in text.toLowerCase().split(RegExp('[^a-z0-9]+')))
    if (_commonWords.contains(word)) word,
};

/// What an import request (SecretRequest.imports) brings into the vault:
/// "a file", "2 files".
String importKind(SecretRequest request) =>
    request.imports.length == 1 ? 'a file' : '${request.imports.length} files';

/// A path as it is, with what could make it read as another shown as
/// visible codes (Fugo): control, bidi and zero-width characters as
/// \u{202E}. Never shortened.
String importPath(String path) => [
  for (final rune in path.runes)
    hiddenRune(rune) ? runeCode(rune) : String.fromCharCode(rune),
].join();

/// Where an imported file is, when that's somewhere that holds keys or
/// credentials (SecretImport.sensitive), in a line; null otherwise.
String? importSensitive(String kind) => switch (kind) {
  '' => null,
  'ssh' => 'This is in your SSH keys folder.',
  'gnupg' => 'This is in your GnuPG keys folder.',
  'aws' => 'This is in your AWS credentials folder.',
  'gcloud' => 'This is in your Google Cloud credentials folder.',
  'kube' => 'This is in your Kubernetes credentials folder.',
  'docker' => 'This is in your Docker credentials folder.',
  'keychains' => "This is in your Mac's keychains folder.",
  'browser' => "This is in a web browser's profile folder.",
  'netrc' => 'This is your .netrc file, which holds passwords for other sites.',
  'claktory' => "This is in Claktory's own folder.",
  _ => 'This is in a folder that holds credentials.',
};

/// What a generate request (SecretRequest.generate) asks for: "a new SSH
/// key".
String keyKind(SecretRequest request) => request.generate.startsWith('ssh-')
    ? 'a new SSH key'
    : request.generate == 'password'
    ? 'a new password'
    : 'a new key';

/// What a password Claktory makes is drawn from, from its spec: "letters,
/// digits and symbols".
String passwordClasses(PasswordSpec spec) {
  final classes = [
    if (spec.lowercase && spec.uppercase)
      'letters'
    else if (spec.lowercase)
      'lowercase letters'
    else if (spec.uppercase)
      'uppercase letters',
    if (spec.digits) 'digits',
    if (spec.symbols) 'symbols',
  ];
  if (classes.length < 2) return classes.firstOrNull ?? 'characters';
  return '${classes.sublist(0, classes.length - 1).join(', ')} and '
      '${classes.last}';
}

/// What a password of [length] characters is, by [spec]: "A 32-character
/// password: letters, digits and symbols".
String passwordSummary(PasswordSpec spec, int length) =>
    'A $length-character password: ${passwordClasses(spec)}';

/// Its strength at [length], as Claktory works it out: whole bits.
int passwordBits(PasswordSpec spec, int length) =>
    (length * spec.bitsPerCharacter).floor();

/// Its strength in a word (Trish: bits are a number few can judge). The
/// backend never makes one under 72 bits, so "weak" is only what's below.
String passwordStrength(int bits) => bits >= 128
    ? 'very strong'
    : bits >= 96
    ? 'strong'
    : bits >= 72
    ? 'fair'
    : 'weak';

/// An agent's request for a secret, in its conversation and in Needs you:
/// what it needs and why, in its color. With an admin agent to pass it to
/// (SecretRequest.admin_agent_id), the person approves the need, or
/// dismisses it, and the admin agent finds the secret or asks for it to be
/// added; Choose a secret… does it directly instead. Without one, the
/// person gives one of their secrets (Your secrets) or adds a new one
/// filled in from the request (New secret), or dismisses it with a word
/// why. In the admin agent's conversation, while it collects the secret
/// (SecretRequest.collecting), it's the new secret to add, filled in.
/// Decided, what was given and when. The backend sends the entry back
/// decided; the card keeps nothing.
class SecretRequestCard extends StatefulWidget {
  const SecretRequestCard(
    this.request, {
    super.key,
    this.shownIn,
    this.direct = false,
    this.onDecided,
  });

  final SecretRequest request;

  /// The agent whose conversation (or Needs you item) shows it: the admin
  /// agent's shows the secret it collects.
  final String? shownIn;

  /// Giving or adding directly, without the card around it: Choose a
  /// secret…'s dialog.
  final bool direct;

  /// Decided from here (the dialog closes).
  final VoidCallback? onDecided;

  @override
  State<SecretRequestCard> createState() => _SecretRequestCardState();
}

class _SecretRequestCardState extends State<SecretRequestCard>
    with AutomaticKeepAliveClientMixin, PublishesAnswer {
  /// While it waits, what the person chose or typed here (a length, a
  /// name, a value) stays when the card scrolls out of view and back
  /// (Zucchero's row 189); it goes with the conversation, as before.
  @override
  bool get wantKeepAlive => _waiting || _signingIn;

  late final _name = TextEditingController(text: widget.request.newSecret.name);

  /// Kept only on this screen: the backend never holds a vault value in
  /// the Workspace, so after a refusal the username is still here to fix.
  final _loginUser = TextEditingController();
  final _loginPassword = TextEditingController();

  /// A signup's email or username: its agent's until the person changes
  /// it.
  late final _signupUser = TextEditingController(
    text: widget.request.signupUsername,
  );

  bool get _signingIn =>
      request.login &&
      request.loginOutcome ==
          SecretLoginOutcome.SECRET_LOGIN_OUTCOME_SIGNING_IN;
  late final _description = TextEditingController(
    text: widget.request.newSecret.description,
  );
  late final List<_VariableEdit> _values = [
    for (final variable in widget.request.newSecret.variables)
      _VariableEdit(name: variable.name, file: variable.file),
  ];
  final _comment = TextEditingController();
  final _commentFocus = FocusNode();

  /// Adding a new secret rather than choosing one; set when first built,
  /// from the person's secrets.
  bool? _adding;

  /// The secret chosen to give; empty for none yet.
  var _chosen = '';
  var _deciding = false;
  String? _error;

  /// When the chosen secret doesn't set every name asked for: give it under
  /// those names too (the default), each the variable picked for it here
  /// (asked name → the secret's variable; empty leaves it out), or as it is.
  var _alias = true;
  final _aliases = <String, String>{};

  /// What the agent's change to its request added, said on the card (N14).
  String? _changed;

  /// Its agent changed it while the person typed in its field (N4b).
  var _changedWhileTyping = false;

  /// The asking agent's name, as last shown.
  var _agentName = '';

  @override
  void didUpdateWidget(SecretRequestCard old) {
    super.didUpdateWidget(old);
    // Decided, it scrolls away like any entry.
    updateKeepAlive();
    if (widget.request.loginOutcome ==
            SecretLoginOutcome.SECRET_LOGIN_OUTCOME_REFUSED &&
        old.request.loginOutcome !=
            SecretLoginOutcome.SECRET_LOGIN_OUTCOME_REFUSED) {
      _loginPassword.clear();
    }
    // The agent proposed another, and the person hadn't changed its first.
    final proposed = widget.request.signupUsername;
    if (proposed != old.request.signupUsername &&
        _signupUser.text == old.request.signupUsername) {
      _signupUser.text = proposed;
    }
    // The agent changed what it asks for: the form starts from that.
    if (old.request.updatedMs != widget.request.updatedMs) {
      // Changed while words were typed (N4b): they stay, and the field
      // says what happened.
      if (commentTyped(_comment)) _changedWhileTyping = true;
      final wanted = widget.request.newSecret;
      _name.text = wanted.name;
      _description.text = wanted.description;
      // What was pasted stays for what it still asks for (N14); what it
      // asks for now and didn't before is said.
      final kept = {
        for (final value in _values)
          if (value.value.text.isNotEmpty) value.name.text: value.value.text,
      };
      final before = {for (final value in _values) value.name.text};
      for (final value in _values) {
        value.dispose();
      }
      _values
        ..clear()
        ..addAll([
          for (final variable in wanted.variables)
            _VariableEdit(name: variable.name, file: variable.file)
              ..value.text = kept[variable.name] ?? '',
        ]);
      final added = [
        for (final variable in wanted.variables)
          if (!before.contains(variable.name)) variable.name,
      ];
      _changed = added.isEmpty ? null : 'Now also asks for ${_and(added)}.';
      _aliases.clear();
      // A choice made for what it asked before isn't one for this.
      _deleteOriginals = false;
    }
  }

  @override
  void dispose() {
    _name.dispose();
    _description.dispose();
    for (final value in _replacingValues) {
      value.value.removeListener(_pasted);
    }
    for (final value in [..._values, ..._replacingValues]) {
      value.dispose();
    }
    _comment.dispose();
    _commentFocus.dispose();
    _loginUser.dispose();
    _signupUser.dispose();
    _loginPassword
      ..clear()
      ..dispose();
    super.dispose();
  }

  SecretRequest get request => widget.request;

  /// Whether the asking agent already has [secret] (given, not only for its
  /// browser to fill in).
  bool _holds(SecretInfo secret) => secret.grants.any(
    (grant) => grant.agentId == request.agentId && !grant.fillOnly,
  );

  /// Whether the person can give [secret] new values: a connection's, or
  /// one made from it, are Claktory's to keep.
  bool _replaceable(SecretInfo secret) =>
      !secret.hasConnection() && !secret.hasExport();

  /// A new value to paste for each of [secret]'s variables, to replace
  /// what it holds.
  List<_VariableEdit> _replacing(SecretInfo secret) {
    if (_replacingId != secret.id) {
      for (final value in _replacingValues) {
        value
          ..value.removeListener(_pasted)
          ..dispose();
      }
      _replacingId = secret.id;
      _replacingValues
        ..clear()
        ..addAll([
          for (final variable in secret.variables)
            _VariableEdit(name: variable.name, file: variable.file)
              ..value.addListener(_pasted),
        ]);
    }
    return _replacingValues;
  }

  var _replacingId = '';
  final _replacingValues = <_VariableEdit>[];

  void _pasted() {
    if (mounted) setState(() {});
  }

  /// Replace and give: [secret] gets the values pasted, for everyone who
  /// has it, and the agent is told.
  Future<void> _replace(SecretInfo secret) async {
    if (_deciding) return;
    await _decide(
      () => AppScope.of(context).decideSecretRequest(
        request.agentId,
        request.id,
        approve: true,
        revision: request.revision,
        secretId: secret.id,
        comment: _comment.text.trim(),
        entries: [
          for (final value in _replacingValues)
            SecretEntry(
              variable: value.name.text,
              value: value.value.text,
              file: value.file,
            ),
        ],
      ),
    );
  }

  /// Sends the agent back to the error: it has the secret already.
  Future<void> _askWhatFailed() async {
    if (_deciding) return;
    await _decide(
      () => AppScope.of(context).decideSecretRequest(
        request.agentId,
        request.id,
        approve: false,
        askWhatFailed: true,
        revision: request.revision,
        comment: _comment.text.trim(),
      ),
    );
  }

  String? get _replaces =>
      request.loginOutcome == SecretLoginOutcome.SECRET_LOGIN_OUTCOME_REFUSED &&
          request.givenSecretName.isNotEmpty
      ? request.givenSecretName
      : null;

  bool get _loginReady =>
      _loginUser.text.trim().isNotEmpty && _loginPassword.text.isNotEmpty;

  Future<void> _signIn() async {
    if (!_loginReady) {
      _notSent();
      return;
    }
    final name = _replaces ?? _name.text.trim();
    if (name.isEmpty) {
      setState(() {
        _error = 'Enter a name for the login.';
        _editing = true;
      });
      _notSent();
      return;
    }
    await _decide(() async {
      await AppScope.of(context).decideSecretRequest(
        request.agentId,
        request.id,
        approve: true,
        // The version the person read: a changed one is refused.
        revision: request.revision,
        name: name,
        description: request.newSecret.description,
        comment: _comment.text.trim(),
        entries: [
          SecretEntry(variable: 'USERNAME', value: _loginUser.text.trim()),
          SecretEntry(variable: 'PASSWORD', value: _loginPassword.text),
        ],
      );
      _loginPassword.clear();
    });
  }

  bool get _signupReady => _signupUser.text.trim().isNotEmpty;

  /// Make account: the email or username shown, and the password's length;
  /// Claktory makes the password itself.
  Future<void> _signUp() async {
    if (!_signupReady) {
      _notSent();
      return;
    }
    final name = _replaces ?? _name.text.trim();
    if (name.isEmpty) {
      setState(() {
        _error = 'Enter a name for the login.';
        _editing = true;
      });
      _notSent();
      return;
    }
    await _decide(
      () => AppScope.of(context).decideSecretRequest(
        request.agentId,
        request.id,
        approve: true,
        revision: request.revision,
        name: name,
        comment: _comment.text.trim(),
        passwordLength: _length ?? 0,
        entries: [
          SecretEntry(variable: 'USERNAME', value: _signupUser.text.trim()),
        ],
      ),
    );
  }

  Future<void> _useLogin() => _decide(
    () => AppScope.of(context).decideSecretRequest(
      request.agentId,
      request.id,
      approve: true,
      revision: request.revision,
      secretId: request.fittingSecretId,
      comment: _comment.text.trim(),
    ),
  );

  /// From before agents described what they need: it names a secret.
  bool get _names => request.secretId.isNotEmpty;

  bool get _waiting =>
      request.state == SecretRequestState.SECRET_REQUEST_STATE_PENDING ||
      request.state == SecretRequestState.SECRET_REQUEST_STATE_APPROVED;

  /// A key for Claktory to make (SecretRequest.generate): Generate, never
  /// a values form or the admin agent.
  bool get _generates => request.generate.isNotEmpty;

  /// Files for the vault to import (SecretRequest.imports): Import, never
  /// a values form or the admin agent.
  bool get _imports => request.imports.isNotEmpty;

  /// An import deletes nothing unless the person says so.
  var _deleteOriginals = false;

  /// A generated key doesn't ask each time it's used, unless the person
  /// turns it on (Matt's call).
  var _askEach = false;

  /// A password to make (generate "password"): its spec, and the length
  /// the person chose, between the spec's shortest and longest (null: as
  /// asked).
  bool get _password => request.generate == 'password';
  int? _length;
  int get _passwordLength => _length ?? request.password.length;

  /// The admin agent took it on, and the person does it here instead (Do
  /// it here, #360 K5).
  var _here = false;

  /// Add it yourself: the form, folded while Ask Rivet leads, is open.
  var _unfolded = false;

  /// The admin agent may choose the secret for this request.
  bool get _adminChooses =>
      request.adminAgentId.isNotEmpty && request.adminCanChoose;

  /// Where the answer stands: the secret chosen, or a new one;
  /// whether the admin agent makes it from a connected service ([derives]),
  /// is offered ([asks]), and leads with the form folded ([leads]); and,
  /// where it can't choose, whether the person picks from their secrets
  /// ([choose]). Where the person gives one of theirs themselves, the
  /// [closest] of them to pick from on the card, the one chosen among them.
  ({
    SecretInfo? chosen,
    bool adding,
    bool derives,
    bool asks,
    bool leads,
    bool choose,
    List<SecretInfo> closest,
    bool near,
  })
  _shape(List<SecretInfo> secrets) {
    final admin = _adminChooses;
    final givable = [
      for (final secret in secrets)
        if (_givable(secret)) secret,
    ];
    final matches = closestMatches(request.newSecret, givable);
    if (_adding == null) {
      // The backend's fit; else, where the person chooses, the closest.
      final fitting =
          secrets
              .where((secret) => secret.id == request.fittingSecretId)
              .firstOrNull ??
          (admin ? null : matches.firstOrNull);
      _adding = fitting == null;
      _chosen = fitting?.id ?? '';
    }
    final found = secrets.where((secret) => secret.id == _chosen).firstOrNull;
    // A connected service is given only by the admin agent making one.
    final adding =
        _adding! || found == null || (found.hasConnection() && !admin);
    final derives = !adding && found.hasConnection();
    // Taken back to do here, it's not offered to the admin agent again.
    final asks = admin && !derives && !_here;
    final leads = asks && adding && !opensLink(request) && !_unfolded;
    final choose = !admin && givable.isNotEmpty;
    final chosen = adding ? null : found;
    // One picked from all of them shows first, with the closest after it.
    final picks = !derives && !leads && (choose || (asks && _unfolded));
    final closest = !picks || matches.isEmpty
        ? const <SecretInfo>[]
        : chosen == null || matches.any((secret) => secret.id == chosen.id)
        ? matches
        : [chosen, ...matches.take(2)];
    return (
      chosen: chosen,
      adding: adding,
      derives: derives,
      asks: asks,
      leads: leads,
      choose: choose,
      closest: closest,
      near: matches.isNotEmpty,
    );
  }

  /// Give [secret], one of the person's, rather than a new one.
  void _pick(SecretInfo secret) => setState(() {
    _adding = false;
    _chosen = secret.id;
    _error = null;
    _aliases.clear();
  });

  /// Add a new one: the form, open.
  void _addNew() => setState(() {
    _adding = true;
    _unfolded = true;
    _error = null;
    _aliases.clear();
  });

  /// Choose from your secrets…: a search over the person's own, those
  /// like the one asked for first.
  Future<void> _chooseOwn(
    BuildContext context,
    List<SecretInfo> secrets,
  ) async {
    SecretInfo? picked;
    await showPanel(
      context,
      title: 'Choose from your secrets',
      builder: (context, close) => _SecretSearch(
        wanted: request.newSecret,
        secrets: [
          for (final secret in secrets)
            if (_givable(secret)) secret,
        ],
        choose: (secret) {
          picked = secret;
          close();
        },
      ),
    );
    final secret = picked;
    if (!mounted || secret == null) return;
    _pick(secret);
  }

  /// Go to Rivet's request: the admin agent's conversation, where its card
  /// to add the secret waits.
  void _goToAdmin(BuildContext context) {
    final id = request.adminAgentId;
    final backend = AppScope.of(context);
    leaveFocusModeForAgent(context, id);
    AppScope.closePage(context);
    if (backend.workspace.workspace.selectedAgentId != id) {
      fireAndLog(backend.selectAgent(id));
    }
    PhoneNavigation.of(context)?.value = true;
  }

  /// The request answered on its own card (#360 K2, K4): give the secret
  /// that fits, or add the one asked for, or let the admin agent choose.
  /// Not the admin agent's add-secret card, a request naming a secret, a
  /// key to make or files to import.
  /// One of the person's secrets this card may give: not a connected
  /// service (given to no one), nor a website login (given only in Settings
  /// → Secrets, never for commands).
  static bool _givable(SecretInfo secret) =>
      !secret.hasConnection() && secret.sites.isEmpty;

  bool get _answers =>
      !widget.direct && !_collect && !_names && !_generates && !_imports;

  /// The admin agent's add-secret card for the request it collects.
  bool get _collect =>
      request.collecting &&
      request.adminAgentId.isNotEmpty &&
      widget.shownIn == request.adminAgentId &&
      widget.shownIn != request.agentId;

  /// The person approves the need, and the admin agent does the rest.
  bool get _approves =>
      !widget.direct &&
      !_collect &&
      !_names &&
      !_generates &&
      !_imports &&
      request.adminAgentId.isNotEmpty;

  Future<void> _give(List<SecretInfo> secrets) async {
    if (_deciding) return;
    final adding = !_names && _adding == true;
    final chosen = secrets.any((secret) => secret.id == _chosen);
    if (!_names && !adding && !chosen) {
      setState(() => _error = 'Choose a secret, or add a new one.');
      _notSent();
      return;
    }
    if (adding && _name.text.trim().isEmpty) {
      setState(() {
        _error = 'Enter a name for the secret.';
        _editing = true;
      });
      _notSent();
      return;
    }
    if (adding && _values.any((v) => v.value.text.isEmpty)) {
      setState(() => _error = 'Enter a value for each variable.');
      _notSent();
      return;
    }
    final secret = secrets.where((secret) => secret.id == _chosen).firstOrNull;
    final missing = !_names && !adding && secret != null
        ? _missing(secret)
        : const <String>[];
    final aliases = {
      if (_alias)
        for (final name in missing)
          if (_aliasFor(name, secret!) case final variable
              when variable.isNotEmpty)
            name: variable,
    };
    await _decide(
      () => AppScope.of(context).decideSecretRequest(
        request.agentId,
        request.id,
        approve: true,
        revision: request.revision,
        secretId: _names || adding ? '' : _chosen,
        name: adding ? _name.text.trim() : '',
        description: adding ? _description.text.trim() : '',
        aliases: aliases,
        asIs: missing.isNotEmpty && aliases.isEmpty,
        comment: _comment.text.trim(),
        entries: [
          if (adding)
            for (final value in _values)
              SecretEntry(
                variable: value.name.text,
                value: value.value.text,
                file: value.file,
              ),
        ],
      ),
    );
  }

  Future<void> _generate() async {
    final name = _name.text.trim();
    if (name.isEmpty) {
      setState(
        () => _error = _password
            ? 'Enter a name for the password.'
            : 'Enter a name for the key.',
      );
      _notSent();
      return;
    }
    await _decide(
      () => AppScope.of(context).decideSecretRequest(
        request.agentId,
        request.id,
        approve: true,
        revision: request.revision,
        name: name,
        askEachTime: _askEach,
        comment: _comment.text.trim(),
        passwordLength: _password ? _length ?? 0 : 0,
      ),
    );
  }

  /// Imports the files; [give] gives them to the agent that asked (Import
  /// and give to…), a choice of its own, never a switch left on (#360
  /// K7, Fugo).
  Future<void> _import({required bool give}) async {
    final name = _name.text.trim();
    if (name.isEmpty) {
      setState(() => _error = 'Enter a name for the secret.');
      _notSent();
      return;
    }
    await _decide(
      () => AppScope.of(context).decideSecretRequest(
        request.agentId,
        request.id,
        approve: true,
        revision: request.revision,
        name: name,
        askEachTime: _askEach,
        comment: _comment.text.trim(),
        grantToAsker: give && !request.grantToNobody,
        deleteOriginals: _deleteOriginals,
      ),
    );
  }

  /// The names asked for that [secret] doesn't set.
  List<String> _missing(SecretInfo secret) {
    final has = {for (final variable in secret.variables) variable.name};
    return [
      for (final variable in request.newSecret.variables)
        if (!has.contains(variable.name)) variable.name,
    ];
  }

  /// The variable of [secret] that [name] is given as: the one picked, or
  /// to start with, when one name is missing and one variable unused, that
  /// one; or the secret's only variable.
  String _aliasFor(String name, SecretInfo secret) {
    final picked = _aliases[name];
    if (picked != null) return picked;
    final asked = {for (final v in request.newSecret.variables) v.name};
    final unused = [
      for (final variable in secret.variables)
        if (!asked.contains(variable.name)) variable.name,
    ];
    if (unused.length == 1 && _missing(secret).length == 1) {
      return unused.single;
    }
    if (secret.variables.length == 1) return secret.variables.single.name;
    return '';
  }

  /// Dismiss: what's typed goes as the reason (N11), and the agent is
  /// told to read it, so a question or a "do it this way" makes it ask
  /// again (Lucy's §7). [reason]: the no's, from focus mode's dock, with
  /// the comment.
  Future<void> _dismiss({String? reason}) => _decide(
    () => AppScope.of(context).decideSecretRequest(
      request.agentId,
      request.id,
      approve: false,
      comment: noComment(reason, _comment.text),
    ),
  );

  /// A decision from focus mode's keys (#514) on its way: refused, it
  /// throws, and one the card stopped (a name missing) throws
  /// [AnswerNotSent], its error on the card.
  var _fromDock = false;

  Future<void> _docked(Future<void> Function() run) async {
    _fromDock = true;
    try {
      await run();
    } finally {
      _fromDock = false;
    }
  }

  void _notSent() {
    if (_fromDock) throw const AnswerNotSent();
  }

  Future<void> _decide(Future<void> Function() send) async {
    if (_deciding) {
      _notSent();
      return;
    }
    if (!await cardWordsIn(this, _comment, rethrowing: _fromDock) || !mounted) {
      return;
    }
    setState(() {
      _deciding = true;
      _error = null;
    });
    try {
      await send();
      widget.onDecided?.call();
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _error = failure.message);
      if (_fromDock) rethrow;
    } finally {
      if (mounted) setState(() => _deciding = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    super.build(context);
    final store = AppScope.of(context).workspace;
    return ListenableBuilder(
      // What's typed changes the card's line; the values pasted, whether
      // its yes can go.
      listenable: Listenable.merge([
        store,
        _comment,
        for (final value in _values) value.value,
        _loginUser,
        _loginPassword,
        _signupUser,
      ]),
      builder: (context, _) {
        // Emptied, what the agent changed is no longer news over the field.
        if (!commentTyped(_comment)) _changedWhileTyping = false;
        final secrets = _secrets = store.workspace.vault.secrets;
        final card = _card(
          context,
          store.agent(request.agentId),
          request.adminAgentId.isEmpty
              ? null
              : store.agent(request.adminAgentId),
          secrets,
        );
        publishAnswer();
        return card;
      },
    );
  }

  /// The person's secrets, as last shown.
  var _secrets = const <SecretInfo>[];

  /// For focus mode's keys (#514): the card's main action (Give, Add and
  /// give, Approve, Generate, Import…), Submit once a comment's typed, and
  /// Dismiss; the secrets to choose from as its choices.
  @override
  CardAnswer? answerNow() {
    if (!_waiting || widget.direct) return null;
    if (request.signup) {
      return CardAnswer(
        key: 'agent:${request.agentId}/secret/${request.id}',
        docked: bareInDock,
        field: bareInDock ? _comment : null,
        yes: 'Make account',
        no: 'Dismiss',
        busy: _deciding,
        error: _error,
        onYes: _deciding || !_signupReady ? null : () => _docked(_signUp),
        onNo: _deciding
            ? null
            : (reason) => _docked(() => _dismiss(reason: reason)),
      );
    }
    if (request.login) {
      final fits = _fits;
      final Future<void> Function() yes = fits ? _useLogin : _signIn;
      return CardAnswer(
        key: 'agent:${request.agentId}/secret/${request.id}',
        docked: bareInDock,
        field: bareInDock ? _comment : null,
        yes: fits ? 'Use it' : 'Sign in',
        no: 'Dismiss',
        busy: _deciding,
        error: _error,
        onYes: _deciding || (!fits && !_loginReady) ? null : () => _docked(yes),
        onNo: _deciding
            ? null
            : (reason) => _docked(() => _dismiss(reason: reason)),
      );
    }
    final secrets = _secrets;
    String yes = '';
    Future<void> Function()? onYes;
    CardAction? second;
    var choices = const <CardChoice>[];
    CardChoice choice(SecretInfo secret) => CardChoice(
      secret.name,
      chosen: _adding == false && _chosen == secret.id,
      choose: () => _pick(secret),
    );
    if (_imports) {
      final blocked = request.imports.any((file) => file.problem.isNotEmpty);
      final give = !request.grantToNobody;
      yes = give ? 'Import and give' : 'Import only';
      onYes = blocked ? null : () => _import(give: give);
      if (give) {
        second = CardAction(
          'Import only',
          _deciding || blocked ? () {} : () => unawaited(_import(give: false)),
        );
      }
    } else if (_generates) {
      yes = 'Generate';
      onYes = _generate;
    } else if (_answers) {
      final approved =
          request.state == SecretRequestState.SECRET_REQUEST_STATE_APPROVED;
      final admin =
          AppScope.of(context).workspace.agent(request.adminAgentId)?.name ??
          request.adminAgentId;
      if (approved && !_here && request.collecting) {
        yes = "Go to $admin's request";
        onYes = () async => _goToAdmin(context);
      } else if (approved && !_here) {
        second = CardAction(
          'Add it here instead',
          _deciding
              ? () {}
              : () => setState(() {
                  _here = true;
                  _error = null;
                }),
        );
      } else if (_shape(secrets).chosen case final chosen?
          when !_shape(secrets).derives && _holds(chosen)) {
        // One it already has: replaced, or the agent asked what failed.
        final replaceable = _replaceable(chosen);
        final replacing = replaceable
            ? _replacing(chosen)
            : const <_VariableEdit>[];
        yes = replaceable
            ? 'Replace and give to $_agentName'
            : 'Ask $_agentName what failed';
        onYes = !replaceable
            ? _askWhatFailed
            : replacing.any((value) => value.value.text.isEmpty)
            ? null
            : () => _replace(chosen);
        if (replaceable && !isPhoneLayout(context)) {
          second = CardAction(
            'Ask $_agentName what failed',
            _deciding ? () {} : () => unawaited(_askWhatFailed()),
          );
        }
      } else {
        final shape = _shape(secrets);
        final chosen = shape.chosen;
        choices = [for (final secret in shape.closest) choice(secret)];
        yes = shape.derives
            ? 'Ask $admin to make it'
            : shape.leads
            ? 'Ask $admin'
            : chosen == null
            ? 'Add and give to $_agentName'
            : 'Give ${chosen.name} to $_agentName';
        // Off until every value is in.
        onYes = shape.derives || shape.leads
            ? _approve
            : chosen == null && _missingValues.isNotEmpty
            ? null
            : () => _give(secrets);
        // On a phone it's a button in the page, under the card's body.
        if (!isPhoneLayout(context)) {
          final idle = _deciding;
          second = shape.leads
              ? CardAction(
                  'Add it yourself',
                  idle ? () {} : () => setState(() => _unfolded = true),
                )
              : shape.asks
              ? CardAction(
                  'Ask $admin',
                  idle ? () {} : () => unawaited(_approve()),
                )
              : shape.choose
              ? CardAction(
                  'Choose from your secrets…',
                  idle ? () {} : () => unawaited(_chooseOwn(context, secrets)),
                )
              : null;
        }
      }
    } else {
      final adding = !_names && _adding == true;
      yes = adding
          ? 'Add and give to $_agentName'
          : _names
          ? 'Give ${request.secretName} to $_agentName'
          : 'Give to $_agentName';
      onYes =
          (!_names && !adding && secrets.isEmpty) ||
              (adding && _missingValues.isNotEmpty)
          ? null
          : () => _give(secrets);
      if (!_names && !_collect) {
        choices = [for (final secret in secrets) choice(secret)];
      }
    }
    final yesNow = onYes;
    // Words typed go with the yes, never in its place (#533): no Submit.
    return CardAnswer(
      key: 'agent:${request.agentId}/secret/${request.id}',
      // On focus mode's stage, its field and buttons are the stage's foot;
      // what Give means stays in the card's line.
      docked: bareInDock,
      field: bareInDock ? _comment : null,
      leading: second,
      yes: yes,
      no: 'Dismiss',
      busy: _deciding,
      error: _error,
      choices: choices.take(9).toList(),
      onYes: _deciding || yesNow == null ? null : () => _docked(yesNow),
      onNo: _deciding
          ? null
          : (reason) => _docked(() => _dismiss(reason: reason)),
    );
  }

  Widget _card(
    BuildContext context,
    Agent? agent,
    Agent? admin,
    List<SecretInfo> secrets,
  ) {
    final palette = Palette.of(context);
    final name = _agentName = agent?.name ?? request.agentId;
    final adminName = admin?.name ?? request.adminAgentId;
    // The admin agent's card is in its color, with its character.
    final shown = _collect ? admin : agent;
    final color = agentColor(shown?.color ?? 'slate');
    final pending = _waiting;
    if (_collect) _adding = true;
    // A new secret's description shows once, inside Edit (N13); a named
    // one's, what it is.
    final description = _names
        ? [
                for (final secret in secrets)
                  if (secret.id == request.secretId) secret.description,
              ].firstOrNull ??
              ''
        : '';
    if (request.login && !widget.direct) {
      return _loginCard(context, palette, agent, color);
    }
    if (widget.direct && widget.onDecided != null) {
      // In Choose a secret…'s dialog, which says whose it is.
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: _pending(context, palette, name, secrets),
      );
    }
    String title;
    if (_imports) {
      title = _asks(name, 'asks to import ${importKind(request)}');
    } else if (_generates) {
      title = _asks(name, 'asks for ${keyKind(request)}');
    } else if (_collect) {
      title =
          '$adminName asks you to add a secret for $name: '
          '${request.newSecret.name}';
    } else if (_names) {
      title = _asks(name, 'asks for ${request.secretName}');
    } else if (_approves) {
      title = _asks(name, 'needs a secret: ${request.newSecret.name}');
    } else {
      title = _asks(name, 'asks for a secret: ${request.newSecret.name}');
    }
    // The names in it are the agent's words: what reorders text shows by
    // its code (proseCodes, Fugo).
    title = proseCodes(title);
    if (pending &&
        !_names &&
        !_generates &&
        !_imports &&
        _adding == null &&
        !_answers) {
      // Chooses the secret that looks like the one asked for, if any;
      // otherwise adds the one it describes.
      final closest = closestSecret(request.newSecret, secrets);
      _adding = closest == null;
      _chosen = closest?.id ?? '';
    }
    return _frame(
      color: color,
      pending: pending,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              if (shown != null && !bare) ...[
                AgentCharacter(agent: shown, size: 20),
                const SizedBox(width: Space.xs + 2),
              ],
              Flexible(child: Text(title, style: _titleStyle(context, color))),
              // The agent changed what it asks for since it asked.
              if (pending && request.updatedMs > 0 && !_collect) ...[
                const SizedBox(width: Space.s),
                Text(
                  'Updated '
                  '${logTime(DateTime.fromMillisecondsSinceEpoch(request.updatedMs.toInt()))}',
                  style: TypeScale.of(context).caption
                      .copyWith(color: palette.textFaint),
                ),
              ],
            ],
          ),
          // What the agent wrote, to decide on: what reorders text shows by
          // its code (proseCodes, Fugo).
          if (description.isNotEmpty) ...[
            const SizedBox(height: Space.xs),
            Markdown(
              proseCodes(description),
              color: palette.textMuted,
              shortLinks: true,
            ),
          ],
          if (pending && _changed != null) ...[
            const SizedBox(height: Space.xs),
            Text(
              _changed!,
              style: TypeScale.of(context).caption
                  .copyWith(color: palette.signal),
            ),
          ],
          if (request.reason.isNotEmpty) ...[
            const SizedBox(height: Space.s),
            Markdown(
              proseCodes(request.reason),
              color: pending ? null : palette.textMuted,
              shortLinks: true,
            ),
          ],
          const SizedBox(height: Space.m),
          if (pending && _imports)
            ..._importing(context, palette, name)
          else if (pending && _generates)
            ..._generating(context, palette, name)
          else if (pending && _answers)
            ..._answer(context, palette, name, admin, adminName, secrets)
          else if (pending)
            ..._pending(context, palette, name, secrets)
          else
            ..._decided(palette, color, name),
        ],
      ),
    );
  }

  /// What [agent] asks, [asks] said after its name; under a head or on a
  /// stage that names it ([bare]), without it.
  String _asks(String agent, String asks) =>
      bare ? '${asks[0].toUpperCase()}${asks.substring(1)}' : '$agent $asks';

  /// The card's own frame, in its agent's color; none under a head or
  /// alone on a stage that says whose it is ([bare]).
  Widget _frame({
    required Color color,
    required bool pending,
    required Widget child,
  }) => bare
      ? child
      : Container(
          padding: const EdgeInsets.all(Space.l),
          decoration: BoxDecoration(
            color: color.withValues(alpha: 0.06),
            border: Border.all(
              color: color.withValues(alpha: pending ? 0.55 : 0.25),
            ),
            borderRadius: BorderRadius.circular(Radii.panel),
          ),
          child: child,
        );

  /// What it asks: an eyebrow in its agent's color in its own frame, the
  /// card's title, bold in the text's, under a head ([bare]).
  TextStyle _titleStyle(BuildContext context, Color color) {
    final type = TypeScale.of(context);
    return bare
        ? type.body.copyWith(
            color: Palette.of(context).text,
            fontWeight: FontWeight.w600,
          )
        : type.caption.copyWith(color: color, fontWeight: FontWeight.w600);
  }

  Widget _loginCard(
    BuildContext context,
    Palette palette,
    Agent? agent,
    Color color,
  ) {
    final type = TypeScale.of(context);
    final name = _agentName;
    final pending = _waiting;
    final site = loginSite(request);
    final fits = _fits;
    const bold = TextStyle(fontWeight: FontWeight.w600);
    return _frame(
      color: color,
      pending: pending,
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              if (agent != null && !bare) ...[
                AgentCharacter(agent: agent, size: 20),
                const SizedBox(width: Space.xs + 2),
              ],
              // The site is Claktory's reading of the page, never the
              // agent's words.
              Flexible(
                child: Text.rich(
                  TextSpan(
                    children: request.signup
                        ? [
                            TextSpan(
                              text: _asks(name, 'asks to make an account on '),
                            ),
                            TextSpan(text: site, style: bold),
                          ]
                        : fits
                        ? [
                            TextSpan(
                              text: proseCodes(
                                'Use your ${request.fittingSecretName} on ',
                              ),
                            ),
                            TextSpan(text: site, style: bold),
                            const TextSpan(text: '?'),
                          ]
                        : [
                            TextSpan(text: _asks(name, 'asks to sign in to ')),
                            TextSpan(text: site, style: bold),
                          ],
                  ),
                  style: type.emphasis.copyWith(
                    color: pending ? palette.text : palette.textMuted,
                  ),
                ),
              ),
            ],
          ),
          if (request.reason.isNotEmpty) ...[
            const SizedBox(height: Space.xs),
            Markdown(
              proseCodes(request.reason),
              color: palette.textMuted,
              shortLinks: true,
            ),
          ],
          const SizedBox(height: Space.m),
          if (pending && request.signup)
            ..._signup(context, palette, name, site)
          else if (pending)
            ..._login(context, palette, name, site, fits)
          else
            ..._decided(palette, color, name),
        ],
      ),
    );
  }

  List<Widget> _login(
    BuildContext context,
    Palette palette,
    String agent,
    String site,
    bool fits,
  ) {
    final type = TypeScale.of(context);
    if (fits) {
      return [
        Text(
          proseCodes('${request.fittingSecretName} · yours'),
          style: type.caption.copyWith(color: palette.textMuted),
        ),
        const SizedBox(height: Space.s),
        CardAnswerBlock(
          focus: _commentFocus,
          field: (_) => _commentField(agent),
          row: _loginRow(
            agent,
            site,
            base: '$agent never sees it.',
            primary: Button(
              label: 'Use it',
              primary: true,
              onPressed: _deciding ? null : _useLogin,
            ),
          ),
        ),
        const SizedBox(height: Space.s),
        QuietLink(
          label: 'Use a different login…',
          onTap: _deciding ? null : _useOtherLogin,
        ),
      ];
    }
    final lookalike =
        request.lookalikeSecretName.isNotEmpty &&
        request.lookalikeSite.isNotEmpty;
    return [
      if (lookalike) ...[
        Text(
          proseCodes(
            'This page is $site, not ${request.lookalikeSite}. Your '
            '${request.lookalikeSecretName} is for ${request.lookalikeSite}.',
          ),
          style: type.body.copyWith(color: palette.danger),
        ),
        const SizedBox(height: Space.m),
      ],
      // Cancel: the device never offers to save what goes to the vault.
      AutofillGroup(
        onDisposeAction: AutofillContextAction.cancel,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Field(
              label: 'Email or username',
              child: TextField(
                controller: _loginUser,
                kind: InputKind.email,
                keyboardType: TextInputType.emailAddress,
                autofillHints: const [AutofillHints.username],
                textInputAction: TextInputAction.next,
                semanticsLabel: 'Email or username for $site',
              ),
            ),
            Field(
              label: 'Password',
              child: TextField(
                controller: _loginPassword,
                kind: InputKind.secret,
                autofillHints: const [AutofillHints.password],
                textInputAction: TextInputAction.done,
                onSubmitted: (_) {
                  if (_loginReady && !_deciding) unawaited(_signIn());
                },
                semanticsLabel: 'Password for $site',
              ),
            ),
          ],
        ),
      ),
      if (_replaces case final given?)
        Text(
          proseCodes(
            'Signing in updates your $given for every agent that uses it.',
          ),
          style: type.caption.copyWith(color: palette.textMuted),
        )
      else if (_editing)
        Field(
          label: 'Name',
          child: TextField(
            controller: _name,
            kind: InputKind.text,
            semanticsLabel: 'Name',
          ),
        )
      else
        _summary(context, palette, const []),
      const SizedBox(height: Space.s),
      CardAnswerBlock(
        focus: _commentFocus,
        field: (_) => _commentField(agent),
        row: _loginRow(
          agent,
          site,
          base: 'Claktory types it on $site only. $agent never sees it.',
          refused:
              request.loginOutcome ==
              SecretLoginOutcome.SECRET_LOGIN_OUTCOME_REFUSED,
          primary: Button(
            label: 'Sign in',
            primary: true,
            onPressed: _deciding || !_loginReady ? null : _signIn,
          ),
        ),
      ),
      if (_otherLogin) ...[
        const SizedBox(height: Space.s),
        QuietLink(
          label: proseCodes('Use your ${request.fittingSecretName} instead'),
          onTap: _deciding ? null : () => setState(() => _otherLogin = false),
        ),
      ],
    ];
  }

  /// An account for the agent to make: the email or username it proposed,
  /// to change; the password Claktory makes, its length to choose; and
  /// that making it accepts the site's terms.
  List<Widget> _signup(
    BuildContext context,
    Palette palette,
    String agent,
    String site,
  ) {
    final type = TypeScale.of(context);
    final email = request.signupEmail;
    final lookalike =
        request.lookalikeSecretName.isNotEmpty &&
        request.lookalikeSite.isNotEmpty;
    return [
      if (lookalike) ...[
        Text(
          proseCodes(
            'This page is $site, not ${request.lookalikeSite}. Your '
            '${request.lookalikeSecretName} is for ${request.lookalikeSite}.',
          ),
          style: type.body.copyWith(color: palette.danger),
        ),
        const SizedBox(height: Space.m),
      ],
      Field(
        label: email ? 'Email' : 'Username',
        child: TextField(
          controller: _signupUser,
          kind: email ? InputKind.email : InputKind.text,
          keyboardType: email ? TextInputType.emailAddress : null,
          autocorrect: false,
          textCapitalization: TextCapitalization.none,
          textInputAction: TextInputAction.done,
          onSubmitted: (_) {
            if (_signupReady && !_deciding) unawaited(_signUp());
          },
          semanticsLabel: email ? 'Email for $site' : 'Username for $site',
        ),
      ),
      _PasswordLength(
        spec: request.password,
        length: _passwordLength,
        onChanged: _deciding
            ? null
            : (length) => setState(() => _length = length),
      ),
      const SizedBox(height: Space.m),
      if (_replaces case final given?)
        Text(
          proseCodes(
            'Trying again saves a new password in your $given, with this '
            '${email ? 'email' : 'username'}.',
          ),
          style: type.caption.copyWith(color: palette.textMuted),
        )
      else if (_editing)
        Field(
          label: 'Name',
          child: TextField(
            controller: _name,
            kind: InputKind.text,
            semanticsLabel: 'Name',
          ),
        )
      else
        _summary(context, palette, const []),
      const SizedBox(height: Space.xs),
      Text(
        "Making the account also accepts $site's terms for you.",
        style: type.caption.copyWith(color: palette.textMuted),
      ),
      const SizedBox(height: Space.s),
      CardAnswerBlock(
        focus: _commentFocus,
        field: (_) => _commentField(agent),
        row: _loginRow(
          agent,
          site,
          base:
              'Claktory makes the password and types it on $site only. '
              'No one ever sees it, $agent included.',
          refused:
              request.loginOutcome ==
              SecretLoginOutcome.SECRET_LOGIN_OUTCOME_REFUSED,
          primary: Button(
            label: 'Make account',
            primary: true,
            onPressed: _deciding || !_signupReady ? null : _signUp,
          ),
        ),
      ),
    ];
  }

  Widget _loginRow(
    String agent,
    String site, {
    required String base,
    bool refused = false,
    required Widget primary,
  }) => ListenableBuilder(
    listenable: _comment,
    builder: (context, _) {
      final palette = Palette.of(context);
      final typed = commentTyped(_comment);
      var color = palette.textFaint;
      final String line;
      if (_deciding) {
        line = 'Sending…';
      } else if (_error case final error?) {
        line = error;
        color = palette.danger;
      } else if (refused && request.signup) {
        line =
            "$site didn't make the account. Check the "
            "${request.signupEmail ? 'email' : 'username'} and try again.";
        color = palette.danger;
      } else if (refused) {
        line = _replaces == null
            ? "$site didn't accept it. Check it and try again."
            : "$site didn't accept your $_replaces. Check it and try again.";
        color = palette.danger;
      } else {
        line = typed ? '$base $agent gets your words either way.' : base;
      }
      if (bareInDock) return CardLine(line, color: color);
      return CardRow(
        quietLine: !typed && !refused && _error == null && !_deciding,
        line: CardLine(line, color: color),
        quiet: [
          Button(
            label: 'Dismiss',
            filled: true,
            onPressed: _deciding ? null : _dismiss,
          ),
        ],
        primary: primary,
      );
    },
  );

  /// A request naming one of the person's secrets (from before agents
  /// described what they need), or the admin agent's card to add the one
  /// it collects (in its color, no Other ways): the one secret layout
  /// (Lucy's Needs you cards §3.5), Give or Add and give.
  List<Widget> _pending(
    BuildContext context,
    Palette palette,
    String agent,
    List<SecretInfo> secrets,
  ) {
    final adding = !_names && _adding == true;
    return [
      if (adding) ..._newSecret(context, palette),
      CardAnswerBlock(
        focus: _commentFocus,
        field: (_) => _commentField(agent),
        row: _row(
          agent,
          base: '$agent never sees the ${_valueWord(adding)}.',
          neverSees: true,
          values: adding,
          primary: Button(
            // The same words on every device, stacking on a phone when
            // they don't fit (Trish 43715).
            label: _names
                ? 'Give ${request.secretName} to $agent'
                : 'Add and give to $agent',
            primary: true,
            onPressed: _deciding || (adding && _missingValues.isNotEmpty)
                ? null
                : () => _give(secrets),
          ),
        ),
      ),
    ];
  }

  /// "value", or "values" when it asks for several.
  String _valueWord(bool adding) =>
      adding && _values.length > 1 ? 'values' : 'value';

  /// The variables still without a value, on a new secret.
  List<String> get _missingValues => [
    for (final value in _values)
      if (value.value.text.isEmpty) value.name.text,
  ];

  /// A new secret, as only the person can supply it: a value to paste for
  /// each variable, then its settings folded into "Saved as … · Edit".
  List<Widget> _newSecret(BuildContext context, Palette palette) => [
    ..._valueFields(context, palette, paste: 'Paste it here'),
    if (_editing) ..._nameFields() else _summary(context, palette, const []),
    const SizedBox(height: Space.s),
  ];

  /// The new secret's name and what it grants, opened by Edit: the
  /// agent's description shows only here (N13).
  List<Widget> _nameFields() => [
    // Each field carries its own name to a screen reader: the
    // label above it may have scrolled away.
    Field(
      label: 'Name',
      child: TextField(
        controller: _name,
        kind: InputKind.text,
        semanticsLabel: 'Name',
      ),
    ),
    Field(
      label: secretGrantsLabel,
      // The agent's words, never Claktory's (Fugo).
      note: request.newSecret.description.isEmpty
          ? secretGrantsNote
          : 'As $_agentName described it. $secretGrantsNote',
      child: TextField(
        controller: _description,
        placeholder: secretGrantsExample,
        kind: InputKind.multiline,
        maxLines: 3,
        semanticsLabel: secretGrantsLabel,
      ),
    ),
  ];

  /// A value to paste for each variable (never one the agent filled in,
  /// Fugo).
  List<Widget> _valueFields(
    BuildContext context,
    Palette palette, {
    String paste = 'Paste the value',
    List<_VariableEdit>? values,
    String Function(String name)? label,
  }) => [
    for (final value in values ?? _values)
      Padding(
        padding: const EdgeInsets.only(bottom: Space.s),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(
              (label ?? (name) => name)(
                value.file ? '${value.name.text} (file)' : value.name.text,
              ),
              style: TypeScale.of(context).caption.copyWith(
                fontFamily: TextStyles.mono,
                color: palette.textMuted,
              ),
            ),
            const SizedBox(height: Space.xs),
            value.file
                ? TextField(
                    controller: value.value,
                    placeholder: 'Paste the file’s contents',
                    kind: InputKind.multiline,
                    autocorrect: false,
                    textCapitalization: TextCapitalization.none,
                    maxLines: 6,
                    minLines: 3,
                    semanticsLabel: '${value.name.text} (file)',
                  )
                : TextField(
                    controller: value.value,
                    placeholder: paste,
                    kind: InputKind.secret,
                    semanticsLabel: value.name.text,
                  ),
            if (!value.file)
              ValueNotes(name: value.name, value: value.value, file: false),
          ],
        ),
      ),
  ];

  /// A key or password for Claktory to make: its settings folded into one
  /// line ("Saved as build-box deploy · For Mista · Doesn't ask each time
  /// · Edit"), Edit opening its name (also the key's comment), a
  /// password's length and Ask each time in place; then the field and
  /// Dismiss · Generate.
  List<Widget> _generating(
    BuildContext context,
    Palette palette,
    String agent,
  ) => [
    if (_editing) ...[
      Field(
        label: 'Name',
        note: _password ? null : "Also the key's comment",
        child: TextField(
          controller: _name,
          kind: InputKind.text,
          semanticsLabel: 'Name',
        ),
      ),
      if (_password) ...[
        _PasswordLength(
          spec: request.password,
          length: _passwordLength,
          onChanged: _deciding
              ? null
              : (length) => setState(() => _length = length),
        ),
        const SizedBox(height: Space.m),
      ],
      _ToggleRow(
        label: askEachTimeLabel,
        note: askEachTimeNote,
        value: _askEach,
        onChanged: (on) => setState(() => _askEach = on),
      ),
      const SizedBox(height: Space.m),
    ] else ...[
      _summary(context, palette, [
        request.grantToNobody ? 'For no one' : 'For $agent',
        _askEach ? 'Asks each time' : "Doesn't ask each time",
        if (_password) '$_passwordLength characters',
      ]),
      const SizedBox(height: Space.s),
    ],
    CardAnswerBlock(
      focus: _commentFocus,
      field: (_) => _commentField(agent),
      row: _row(
        agent,
        base: _password
            ? 'No one ever sees it, $agent included.'
            : 'No one ever sees its private half, $agent included.',
        primary: Button(
          label: 'Generate',
          primary: true,
          onPressed: _deciding ? null : _generate,
        ),
      ),
    ),
  ];

  /// Files for the vault: whether whom it asks for may have been led to
  /// (it read another's words), each file's box whole as Claktory found
  /// it (its full path, size, when it changed, a fingerprint, where it is
  /// if that holds keys, and why it can't be imported now; Fugo), its
  /// settings folded into one line (Edit: the name, Ask each time,
  /// deleting the originals), the field, then Dismiss · Import only ·
  /// Import and give to… (#360 K7: two deliberate choices).
  List<Widget> _importing(BuildContext context, Palette palette, String agent) {
    final blocked = request.imports.any((file) => file.problem.isNotEmpty);
    final one = request.imports.length == 1;
    return [
      if (request.askerReadPipes) ...[
        _ReadOutside(agent: agent),
        const SizedBox(height: Space.m),
      ],
      for (final file in request.imports) ...[
        _ImportFile(file),
        const SizedBox(height: Space.s),
      ],
      Text(
        'Files are stored exactly as they are, binary files too.',
        style: TypeScale.of(context).caption.copyWith(color: palette.textFaint),
      ),
      const SizedBox(height: Space.s),
      if (_editing) ...[
        const SizedBox(height: Space.xs),
        Field(
          label: 'Name',
          child: TextField(
            controller: _name,
            kind: InputKind.text,
            semanticsLabel: 'Name',
          ),
        ),
        _ToggleRow(
          label: askEachTimeLabel,
          note: askEachTimeNote,
          value: _askEach,
          onChanged: _deciding ? null : (on) => setState(() => _askEach = on),
        ),
        const SizedBox(height: Space.m),
        _ToggleRow(
          label: one
              ? 'Delete the original after it’s imported'
              : 'Delete the originals after they’re imported',
          note: 'Deleted like any file, not securely erased.',
          value: _deleteOriginals,
          onChanged: _deciding
              ? null
              : (on) => setState(() => _deleteOriginals = on),
        ),
        const SizedBox(height: Space.m),
      ] else ...[
        _summary(context, palette, [
          _askEach ? 'Asks each time' : "Doesn't ask each time",
          _deleteOriginals
              ? (one ? 'Deletes the original' : 'Deletes the originals')
              : (one ? 'Keeps the original' : 'Keeps the originals'),
        ]),
        const SizedBox(height: Space.s),
      ],
      CardAnswerBlock(
        focus: _commentFocus,
        field: (_) => _commentField(agent),
        row: _row(
          agent,
          base: blocked
              ? "It can't be imported as it is."
              : request.grantToNobody
              ? "No one sees what's in it. No agent gets it until you give it "
                    'to one.'
              : "No one sees what's in it, $agent included.",
          baseColor: blocked ? palette.danger : null,
          second: request.grantToNobody
              ? null
              : Button(
                  label: 'Import only',
                  filled: true,
                  onPressed: _deciding || blocked
                      ? null
                      : () => _import(give: false),
                ),
          primary: request.grantToNobody
              ? Button(
                  label: 'Import only',
                  primary: true,
                  onPressed: _deciding || blocked
                      ? null
                      : () => _import(give: false),
                )
              : Button(
                  label: 'Import and give to $agent',
                  primary: true,
                  onPressed: _deciding || blocked
                      ? null
                      : () => _import(give: true),
                ),
        ),
      ),
    ];
  }

  /// The request, answered here (#360): one main action, chosen by what
  /// the vault holds (fitting_secret, the backend's choice). A secret that
  /// fits: Give it. A connected service that can make it: Let the admin
  /// agent make it. None: a field per value to paste, under Get it on
  /// {host} where the agent gave a link, and Add and give. Other ways…
  /// gives one of the person's other secrets, a new one, or the admin
  /// agent's choice. Once the admin agent has it, its wait, and Add it
  /// here instead.
  List<Widget> _answer(
    BuildContext context,
    Palette palette,
    String agent,
    Agent? admin,
    String adminName,
    List<SecretInfo> secrets,
  ) {
    final type = TypeScale.of(context);
    final approved =
        request.state == SecretRequestState.SECRET_REQUEST_STATE_APPROVED;
    if (approved && !_here && request.collecting) {
      // It found none and asked the person to add it, in its own
      // conversation: that's where this goes on.
      return [
        _row(
          agent,
          base: adminWaitLine(request, admin, adminName),
          baseColor: palette.textMuted,
          primary: Button(
            label: "Go to $adminName's request",
            primary: true,
            onPressed: () => _goToAdmin(context),
          ),
        ),
      ];
    }
    if (approved && !_here) {
      // Nothing waits on the person: no primary.
      return [
        _row(
          agent,
          base: adminWaitLine(request, admin, adminName),
          baseColor: palette.textMuted,
          second: Button(
            label: 'Add it here instead',
            filled: true,
            onPressed: _deciding
                ? null
                : () => setState(() {
                    _here = true;
                    _error = null;
                  }),
          ),
        ),
      ];
    }
    final shape = _shape(secrets);
    final chosen = shape.chosen;
    final adding = shape.adding;
    final derives = shape.derives;
    final variables = [
      for (final variable in request.newSecret.variables) variable.name,
    ];
    final link = request.link;
    final showsLink = adding && opensLink(request);
    final idle = !_deciding;
    final Widget primary;
    final String base;
    var neverSees = false;
    // The one other way, beside the primary: Add it yourself while Ask
    // Rivet leads, else Ask Rivet, or where it can't choose, the person's
    // own secrets.
    final ({String label, VoidCallback run})? other;
    // One it already has: the same value again changes nothing, so a new
    // one replaces it for everyone, or the agent is asked what failed.
    final held = chosen != null && !derives && _holds(chosen);
    final replaceable = held && _replaceable(chosen);
    final replacing = replaceable
        ? _replacing(chosen)
        : const <_VariableEdit>[];
    if (held) {
      primary = replaceable
          ? Button(
              label: 'Replace and give to $agent',
              primary: true,
              onPressed:
                  !idle || replacing.any((value) => value.value.text.isEmpty)
                  ? null
                  : () => _replace(chosen),
            )
          : Button(
              label: 'Ask $agent what failed',
              primary: true,
              onPressed: idle ? _askWhatFailed : null,
            );
      base = '$agent never sees the value.';
      neverSees = true;
      other = replaceable
          ? (label: 'Ask $agent what failed', run: _askWhatFailed)
          : null;
    } else if (derives) {
      primary = Button(
        label: 'Ask $adminName to make it',
        primary: true,
        onPressed: idle ? _approve : null,
      );
      base = '$adminName makes one from your ${chosen!.name} connection.';
      other = null;
    } else if (shape.leads) {
      primary = Button(
        label: 'Ask $adminName',
        primary: true,
        onPressed: idle ? _approve : null,
      );
      base = askAdminLine(adminName, agent);
      other = (
        label: 'Add it yourself',
        run: () => setState(() => _unfolded = true),
      );
    } else {
      primary = Button(
        // The same words on every device, stacking on a phone when they
        // don't fit (Trish 43715).
        label: chosen == null
            ? 'Add and give to $agent'
            : 'Give ${chosen.name} to $agent',
        primary: true,
        onPressed: !idle || (adding && _missingValues.isNotEmpty)
            ? null
            : () => _give(secrets),
      );
      base = '$agent never sees the ${_valueWord(adding)}.';
      neverSees = true;
      other = shape.asks
          ? (label: 'Ask $adminName', run: () => unawaited(_approve()))
          : shape.choose
          ? (
              label: 'Choose from your secrets…',
              run: () => unawaited(_chooseOwn(context, secrets)),
            )
          : null;
    }
    // On a phone, the other way is a full-width button in the page, under
    // the body; the thumb row keeps Dismiss and the primary.
    final inPage = bareInDock && isPhoneLayout(context);
    final closest = shape.closest;
    if (held) {
      return [
        _fitTile(context, palette, chosen, variables, held: true),
        const SizedBox(height: Space.m),
        Container(
          key: const ValueKey('secret-already-has'),
          padding: const EdgeInsets.all(Space.m),
          decoration: BoxDecoration(
            color: palette.hover,
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          child: Text(
            proseCodes(
              replaceable
                  ? '$agent already has ${chosen.name}, so giving it again '
                        'hands over the same value. If it may be expired or '
                        'missing a permission, paste a new one. If not, ask '
                        '$agent what failed.'
                  : '$agent already has ${chosen.name}, so giving it again '
                        'hands over the same value. Ask $agent what failed.',
            ),
            style: type.body.copyWith(color: palette.textMuted),
          ),
        ),
        const SizedBox(height: Space.m),
        if (replaceable) ...[
          if (opensLink(request)) ...[
            Align(
              alignment: AlignmentDirectional.centerStart,
              child: LinkDrag(
                url: Uri.parse(link),
                label: 'Get a new one on ${request.linkHost}',
                child: Button(
                  label: 'Get a new one on ${request.linkHost}',
                  filled: true,
                  onPressed: () =>
                      unawaited(openLink(context, Uri.parse(link))),
                ),
              ),
            ),
            const SizedBox(height: Space.m),
          ],
          ..._valueFields(
            context,
            palette,
            values: replacing,
            label: (name) => 'New value for $name',
            paste: 'Paste it here',
          ),
        ],
        if (inPage && other != null) ...[
          SizedBox(
            height: 50,
            child: Button(
              label: other.label,
              filled: true,
              onPressed: idle ? other.run : null,
            ),
          ),
          const SizedBox(height: Space.m),
        ],
        CardAnswerBlock(
          focus: _commentFocus,
          field: (_) => _commentField(agent),
          row: _row(
            agent,
            base: base,
            neverSees: neverSees,
            values: replaceable,
            pasting: replacing,
            second: other == null || inPage
                ? null
                : Button(
                    label: other.label,
                    filled: true,
                    onPressed: idle ? other.run : null,
                  ),
            primary: primary,
          ),
        ),
      ];
    }
    return [
      if (showsLink) ...[
        Align(
          alignment: AlignmentDirectional.centerStart,
          child: LinkDrag(
            url: Uri.parse(link),
            label: 'Get it on ${request.linkHost}',
            child: Button(
              label: 'Get it on ${request.linkHost}',
              filled: true,
              onPressed: () => unawaited(openLink(context, Uri.parse(link))),
            ),
          ),
        ),
        // The agent's words, quoted as its own, never as Claktory's
        // (Fugo).
        if (request.steps.isNotEmpty) ...[
          const SizedBox(height: Space.xs),
          Text(
            proseCodes('$agent: “${request.steps}”'),
            style: type.caption.copyWith(
              color: palette.textMuted,
              fontStyle: FontStyle.italic,
            ),
          ),
        ],
        const SizedBox(height: Space.m),
      ],
      if (closest.isNotEmpty) ...[
        _closestMatches(
          context,
          palette,
          closest,
          chosen: chosen,
          // Beside Ask Rivet, all of them are here too.
          everything: shape.choose
              ? null
              : () => unawaited(_chooseOwn(context, secrets)),
        ),
        const SizedBox(height: Space.m),
      ] else if (chosen != null && !derives) ...[
        _fitTile(context, palette, chosen, variables),
        const SizedBox(height: Space.m),
      ] else if (chosen != null && variables.isNotEmpty) ...[
        Text(
          variables.length == 1
              ? 'Sets ${variables.single}'
              : 'Sets ${_and(variables)}',
          style: type.caption.copyWith(
            fontFamily: TextStyles.mono,
            color: palette.textFaint,
          ),
        ),
        const SizedBox(height: Space.m),
      ],
      if (chosen != null && !derives && _missing(chosen).isNotEmpty)
        _mismatch(palette, agent, chosen),
      // Folded under Ask Rivet: that nothing fits, unless some of theirs
      // are close (under Add it yourself), when it says nothing of none.
      if (adding && shape.leads) ...[
        if (!shape.near) ...[
          Container(
            key: const ValueKey('secret-none-fits'),
            padding: const EdgeInsets.all(Space.m),
            decoration: BoxDecoration(
              color: palette.hover,
              borderRadius: BorderRadius.circular(Radii.control),
            ),
            child: Text(
              proseCodes(noneFitsLine(variables)),
              style: type.body.copyWith(color: palette.textMuted),
            ),
          ),
          const SizedBox(height: Space.m),
        ],
      ] else if (adding)
        ..._newSecret(context, palette),
      if (inPage && other != null) ...[
        SizedBox(
          height: 50,
          child: Button(
            label: other.label,
            filled: true,
            onPressed: idle ? other.run : null,
          ),
        ),
        const SizedBox(height: Space.m),
      ],
      CardAnswerBlock(
        focus: _commentFocus,
        field: (_) => _commentField(agent),
        row: _row(
          agent,
          base: base,
          neverSees: neverSees,
          values: adding && !shape.leads,
          second: other == null || inPage
              ? null
              : Button(
                  label: other.label,
                  filled: true,
                  onPressed: idle ? other.run : null,
                ),
          primary: primary,
        ),
      ),
    ];
  }

  /// The secret of the person's that fits (or was chosen): its name, what
  /// it sets, and Add a new one.
  Widget _fitTile(
    BuildContext context,
    Palette palette,
    SecretInfo secret,
    List<String> variables, {
    bool held = false,
  }) {
    final type = TypeScale.of(context);
    final sets = [for (final variable in secret.variables) variable.name];
    // At large text, Add a new one goes under the name, which takes the
    // tile's width rather than breaking a letter to a line beside it.
    final stacked = largeText(context);
    final Widget addNew = held
        ? Container(
            key: const ValueKey('secret-has-it'),
            padding: const EdgeInsets.symmetric(
              horizontal: Space.s,
              vertical: 2,
            ),
            decoration: BoxDecoration(
              color: palette.hover,
              borderRadius: BorderRadius.circular(Radii.control),
            ),
            child: Text(
              '$_agentName has it',
              style: type.caption.copyWith(
                color: palette.text,
                fontWeight: FontWeight.w500,
              ),
            ),
          )
        : Button(
            label: 'Add a new one',
            filled: true,
            onPressed: _deciding ? null : _addNew,
          );
    return Container(
      key: const ValueKey('secret-fit-tile'),
      padding: const EdgeInsets.symmetric(
        horizontal: Space.m,
        vertical: Space.s,
      ),
      decoration: BoxDecoration(
        border: Border.all(color: palette.hairline),
        borderRadius: BorderRadius.circular(Radii.control),
      ),
      child: Row(
        children: [
          ExtensionGlyph(icon: 'key-round', name: '', color: palette.textMuted),
          const SizedBox(width: Space.s),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  proseCodes(secret.name),
                  style: type.body.copyWith(
                    color: palette.text,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                if (sets.isNotEmpty)
                  Text(
                    'Sets ${_and(sets)}',
                    style: type.caption.copyWith(color: palette.textMuted),
                  ),
                if (stacked) ...[const SizedBox(height: Space.s), addNew],
              ],
            ),
          ),
          if (!stacked) ...[const SizedBox(width: Space.s), addNew],
        ],
      ),
    );
  }

  /// Closest matches: the person's secrets most like the one asked for,
  /// one a tap away, the chosen one checked; Add a new one while one is
  /// chosen, and with [everything], Choose from your secrets… for the rest.
  Widget _closestMatches(
    BuildContext context,
    Palette palette,
    List<SecretInfo> closest, {
    required SecretInfo? chosen,
    required VoidCallback? everything,
  }) {
    final type = TypeScale.of(context);
    final idle = !_deciding;
    final phone = isPhoneLayout(context);
    return Column(
      key: const ValueKey('secret-closest'),
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          'Closest matches',
          style: type.caption.copyWith(
            color: palette.textMuted,
            fontWeight: FontWeight.w500,
          ),
        ),
        const SizedBox(height: Space.xs),
        Container(
          padding: const EdgeInsets.all(Space.xs / 2),
          decoration: BoxDecoration(
            border: Border.all(color: palette.hairline),
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              for (final secret in closest)
                _closestRow(
                  context,
                  palette,
                  secret,
                  picked: secret.id == chosen?.id,
                  phone: phone,
                ),
            ],
          ),
        ),
        if (chosen != null || everything != null) ...[
          const SizedBox(height: Space.s),
          Wrap(
            spacing: Space.s,
            runSpacing: Space.s,
            children: [
              if (chosen != null)
                Button(
                  label: 'Add a new one',
                  filled: true,
                  onPressed: idle ? _addNew : null,
                ),
              if (everything != null)
                Button(
                  label: 'Choose from your secrets…',
                  filled: true,
                  onPressed: idle ? everything : null,
                ),
            ],
          ),
        ],
      ],
    );
  }

  Widget _closestRow(
    BuildContext context,
    Palette palette,
    SecretInfo secret, {
    required bool picked,
    required bool phone,
  }) {
    final type = TypeScale.of(context);
    final sets = [for (final variable in secret.variables) variable.name];
    final pick = _deciding ? null : () => _pick(secret);
    return Semantics(
      button: true,
      selected: picked,
      label: secret.name,
      excludeSemantics: true,
      onTap: pick,
      child: Pressable(
        onTap: pick,
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(minHeight: phone ? 44 : 32),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.s,
            vertical: Space.xs,
          ),
          decoration: BoxDecoration(
            color: picked
                ? palette.selected
                : hovered
                ? palette.hover
                : null,
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          child: Row(
            children: [
              ExtensionGlyph(
                icon: 'key-round',
                name: '',
                color: palette.textMuted,
              ),
              const SizedBox(width: Space.s),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: [
                    Text(
                      proseCodes(secret.name),
                      style: type.body.copyWith(
                        color: palette.text,
                        fontWeight: picked ? FontWeight.w600 : null,
                      ),
                    ),
                    if (sets.isNotEmpty)
                      Text(
                        'Sets ${_and(sets)}',
                        style: type.caption.copyWith(color: palette.textMuted),
                      ),
                  ],
                ),
              ),
              if (picked) ...[
                const SizedBox(width: Space.s),
                ExtensionGlyph(icon: 'check', name: '', color: palette.signal),
              ],
            ],
          ),
        ),
      ),
    );
  }

  /// The field, open from the start (Lucy's rule 4): its words go with
  /// whichever the person presses (D4), as the reason with Dismiss.
  /// Return in it sends nothing (rule 6).
  Widget _commentField(String agent) => bareInDock
      ? const SizedBox.shrink()
      : DecisionComment(
          controller: _comment,
          focusNode: _commentFocus,
          agent: agent,
          enabled: !_deciding,
          above: _changedWhileTyping && commentTyped(_comment)
              ? '$_agentName updated this request while you were typing. Your '
                    'words are kept.'
              : null,
        );

  /// The card's row (Lucy's rule 2): what pressing does, then Dismiss,
  /// any [second] action and the [primary]. Its buttons never change as
  /// the person types (rule 7); the line does: with [values] (a new
  /// secret), what's still to paste, or that Dismiss discards what was
  /// pasted; with words typed, that the agent gets them either way. Else
  /// [base] ([neverSees]: "Kai never sees the value", which words join).
  /// Sending, it says so; refused, why, in `danger`.
  Widget _row(
    String agent, {
    required String base,
    Color? baseColor,
    bool neverSees = false,
    bool values = false,
    List<_VariableEdit>? pasting,
    Widget? second,
    Widget? primary,
  }) => ListenableBuilder(
    listenable: Listenable.merge([
      _comment,
      for (final value in pasting ?? _values) value.value,
    ]),
    builder: (context, _) {
      final palette = Palette.of(context);
      final typed = commentTyped(_comment);
      final edits = pasting ?? _values;
      final pasted =
          values && edits.any((value) => value.value.text.isNotEmpty);
      final missing = values
          ? [
              for (final value in edits)
                if (value.value.text.isEmpty) value.name.text,
            ]
          : const <String>[];
      final either = '$agent gets your words either way.';
      final String line;
      var color = baseColor ?? palette.textFaint;
      // Only "June never sees the values." as it is: a hint (Lucy 45566).
      var hint = false;
      if (_deciding) {
        line = 'Sending…';
        color = palette.textFaint;
      } else if (_error case final error?) {
        line = error;
        color = palette.danger;
      } else if (pasted && missing.isNotEmpty) {
        line = 'Enter ${_and(missing)} first.';
      } else if (pasted) {
        line = typed
            ? 'Dismiss discards what you pasted. $either'
            : 'Dismiss discards what you pasted.';
      } else if (typed && neverSees) {
        // "Kai never sees the value." → "Kai gets your words either way,
        // and never sees the value."
        line =
            '$agent gets your words either way, and '
            '${base.substring(agent.length + 1)}';
      } else {
        line = typed ? '$base $either' : base;
        hint = !typed && neverSees;
      }
      // On focus mode's stage its buttons are the stage's foot.
      if (bareInDock) return CardLine(line, color: color);
      return CardRow(
        quietLine: hint,
        line: CardLine(line, color: color),
        quiet: [
          // Its words go as the reason (N11): the agent reads them.
          Button(
            label: 'Dismiss',
            filled: true,
            onPressed: _deciding ? null : _dismiss,
          ),
          ?second,
        ],
        primary: primary,
      );
    },
  );

  /// Its settings are open to change (Edit), on a new secret, a key to
  /// make or files to import.
  var _editing = false;

  /// On a login request one of the person's logins fits: they chose to sign
  /// in with another instead.
  var _otherLogin = false;

  /// One of the person's logins fits, and they haven't chosen another.
  bool get _fits => request.fittingSecretId.isNotEmpty && !_otherLogin;

  /// Signs in with another login than the one that fits, saved under a
  /// name of its own ("X login 2"), since that one's is taken.
  void _useOtherLogin() {
    final taken = {
      for (final secret in AppScope.of(
        context,
      ).workspace.workspace.vault.secrets)
        secret.name,
    };
    final base = _name.text.trim();
    if (taken.contains(base)) {
      var n = 2;
      while (taken.contains('$base $n')) {
        n++;
      }
      _name.text = '$base $n';
    }
    setState(() => _otherLogin = true);
  }

  /// "Saved as Resend · For Mista · Asks each time · Edit": the secret's
  /// name and its settings, folded into one line (N15, Lucy's §3.5).
  Widget _summary(BuildContext context, Palette palette, List<String> more) =>
      ListenableBuilder(
        listenable: _name,
        builder: (context, _) => Wrap(
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: Space.s,
          children: [
            Text(
              [
                _name.text.trim().isEmpty
                    ? 'Not named yet'
                    : 'Saved as ${_name.text.trim()}',
                ...more,
              ].join(' · '),
              style: TypeScale.of(context).caption
                  .copyWith(color: palette.textMuted),
            ),
            QuietLink(
              label: 'Edit',
              onTap: () => setState(() => _editing = true),
            ),
          ],
        ),
      );

  Future<void> _approve() => _decide(
    () => AppScope.of(context).decideSecretRequest(
      request.agentId,
      request.id,
      approve: true,
      revision: request.revision,
      approveOnly: true,
      comment: _comment.text.trim(),
    ),
  );

  /// The chosen secret doesn't set every name the agent asked for: which
  /// it doesn't, and whether to give it under those names too, each as
  /// which of its variables, or as it is.
  Widget _mismatch(Palette palette, String agent, SecretInfo secret) {
    final missing = _missing(secret);
    final own = [for (final variable in secret.variables) variable.name];
    // Several rows, one per name asked for, to say which variable each is.
    final rows = missing.length > 1 || own.length > 1;
    final caption = TypeScale.of(context).caption
        .copyWith(color: palette.textMuted);
    final mono = TypeScale.of(context).caption
        .copyWith(fontFamily: TextStyles.mono, color: palette.text);
    return Padding(
      padding: const EdgeInsets.only(bottom: Space.l),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            mismatchLine(
              agent: agent,
              asked: [
                for (final variable in request.newSecret.variables)
                  variable.name,
              ],
              sets: own,
            ),
            style: caption,
          ),
          const SizedBox(height: Space.s),
          _ToggleRow(
            label: missing.length == 1
                ? 'Also give it as ${missing.single}'
                : 'Also give it under the names $agent asked for',
            note: _alias
                ? rows
                      ? null
                      : '$agent gets its value as ${own.single} and '
                            '${missing.single}.'
                : own.length == 1
                ? '$agent gets it only as ${own.single}.'
                : '$agent gets it under its own names only.',
            value: _alias,
            onChanged: (on) => setState(() => _alias = on),
          ),
          if (_alias && rows)
            for (final name in missing)
              Padding(
                padding: const EdgeInsets.only(top: Space.s),
                child: _aliasRow(
                  name: Text(name, style: mono),
                  choice: Select<String>(
                    value: _aliasFor(name, secret),
                    options: [
                      for (final variable in secret.variables)
                        SelectOption(variable.name, 'Same as ${variable.name}'),
                      const SelectOption('', 'Leave it out'),
                    ],
                    onChanged: (variable) =>
                        setState(() => _aliases[name] = variable),
                  ),
                ),
              ),
        ],
      ),
    );
  }

  /// A name asked for and which of the secret's variables it is: side by
  /// side, or on a phone the choice under the name, the column's width.
  Widget _aliasRow({required Widget name, required Widget choice}) {
    if (isPhoneLayout(context)) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          name,
          const SizedBox(height: Space.xs),
          choice,
        ],
      );
    }
    return Row(
      children: [
        Expanded(child: name),
        const SizedBox(width: Space.s),
        SizedBox(width: 280, child: choice),
      ],
    );
  }

  /// Given by the admin agent: which secret, under which names, by
  /// whom and when, then its why in its own words, quoted.
  List<Widget> _givenByAdmin(Palette palette, int decided) {
    final type = TypeScale.of(context);
    final admin =
        AppScope.of(context).workspace.agent(request.adminAgentId)?.name ??
        'The admin agent';
    final names = [
      for (final variable in request.newSecret.variables) variable.name,
    ];
    return [
      Container(
        key: const ValueKey('secret-given-tile'),
        padding: const EdgeInsets.symmetric(
          horizontal: Space.m,
          vertical: Space.s,
        ),
        decoration: BoxDecoration(
          border: Border.all(color: palette.hairline),
          borderRadius: BorderRadius.circular(Radii.control),
        ),
        child: Row(
          children: [
            ExtensionGlyph(
              icon: 'key-round',
              name: '',
              color: palette.textMuted,
            ),
            const SizedBox(width: Space.s),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    proseCodes(request.givenSecretName),
                    style: type.body.copyWith(
                      color: palette.text,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  Text(
                    [
                      if (names.isNotEmpty) 'Given as ${_and(names)}',
                      'by $admin',
                      if (decided > 0)
                        logTime(DateTime.fromMillisecondsSinceEpoch(decided)),
                    ].join(' · '),
                    style: type.caption.copyWith(color: palette.textMuted),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
      // Its words, quoted as its own, never as Claktory's.
      if (request.givenWhy.isNotEmpty) ...[
        const SizedBox(height: Space.s),
        Text(
          proseCodes('$admin: “${request.givenWhy}”'),
          style: type.body.copyWith(
            color: palette.textMuted,
            fontStyle: FontStyle.italic,
          ),
        ),
      ],
    ];
  }

  List<Widget> _decided(Palette palette, Color color, String agent) {
    final dismissed =
        request.state == SecretRequestState.SECRET_REQUEST_STATE_DISMISSED;
    // Left unanswered too long: the agent was told and can ask again.
    final expired =
        request.state == SecretRequestState.SECRET_REQUEST_STATE_EXPIRED;
    // The agent took it back (its reason is the comment).
    final withdrawn =
        request.state == SecretRequestState.SECRET_REQUEST_STATE_WITHDRAWN;
    final decided = request.decidedMs.toInt();
    final byAdmin = _byAdmin(request);
    if (byAdmin && request.givenSecretName.isNotEmpty) {
      return _givenByAdmin(palette, decided);
    }
    return [
      // Who decided: the person (not when it expired, the agent took it
      // back, or it may have been the admin agent).
      Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (!expired && !withdrawn && !byAdmin) ...[
            const PersonAvatar(size: 16),
            const SizedBox(width: Space.xs + 2),
          ],
          Flexible(
            child: Text.rich(
              TextSpan(
                children: [
                  TextSpan(
                    // The card's own outcome, as Needs you and History
                    // say it (Lucy's §8).
                    text: secretOutcome(
                      request,
                      agent: agent,
                      collected:
                          widget.shownIn != null &&
                          widget.shownIn == request.adminAgentId &&
                          widget.shownIn != request.agentId,
                    ),
                    style: TextStyle(
                      color: dismissed || expired || withdrawn
                          ? palette.textMuted
                          : color,
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                  if (decided > 0)
                    TextSpan(
                      text:
                          ' · ${logTime(DateTime.fromMillisecondsSinceEpoch(decided))}',
                      style: TextStyle(color: palette.textFaint),
                    ),
                ],
              ),
              style: TypeScale.of(context).caption,
            ),
          ),
        ],
      ),
      if (request.comment.isNotEmpty) ...[
        const SizedBox(height: Space.xs),
        Text(
          '“${request.comment}”',
          style: TypeScale.of(context).body.copyWith(color: palette.textMuted),
        ),
      ],
      // What was imported (or would have been): each file, as found.
      if (_imports)
        for (final file in request.imports) ...[
          const SizedBox(height: Space.xs),
          Text(
            '${importPath(file.path)} · ${formatBytes(file.size)} · '
            'fingerprint ${file.fingerprint}',
            style: TypeScale.of(context).caption.copyWith(
              fontFamily: TextStyles.mono,
              color: palette.textMuted,
            ),
          ),
        ],
      if (request.publicKey.isNotEmpty) ...[
        const SizedBox(height: Space.m),
        // Its public half, to put where the agent will use it (#360 K6):
        // Copy key and Open {host}, staying on the card (Lucy's §3.5).
        _PublicKey(request),
        if (request.doneMs > 0) ...[
          const SizedBox(height: Space.s),
          Text(
            'Done. $agent knows the key is in place.',
            style: TypeScale.of(context).caption.copyWith(color: color),
          ),
        ],
      ],
    ];
  }
}

/// A password Claktory makes: what it is, its strength, and its length to
/// change between the spec's shortest and longest, with − and +.
class _PasswordLength extends StatelessWidget {
  const _PasswordLength({
    required this.spec,
    required this.length,
    required this.onChanged,
  });

  final PasswordSpec spec;
  final int length;
  final ValueChanged<int>? onChanged;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final shortest = spec.shortest;
    final longest = spec.longest;
    Widget step(String label, String icon, int to) {
      final enabled = onChanged != null && to >= shortest && to <= longest;
      return Opacity(
        opacity: enabled ? 1 : 0.4,
        child: GlyphButton(
          label: label,
          active: false,
          onTap: enabled ? () => onChanged!(to) : () {},
          glyph: (color) =>
              ExtensionGlyph(icon: icon, name: label, color: color),
        ),
      );
    }

    final notes = [
      if (spec.allowed.isNotEmpty) 'Only these characters: ${spec.allowed}',
      if (spec.avoidSimilar) 'No characters that look alike, such as 0 and O.',
      if (spec.maxLength > 0 && longest == spec.maxLength)
        'The service accepts at most ${spec.maxLength} characters.',
    ];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          passwordSummary(spec, length),
          style: type.body.copyWith(color: palette.text),
        ),
        const SizedBox(height: Space.xs),
        Wrap(
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: Space.s,
          runSpacing: Space.xs,
          children: [
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                step('Shorter', 'minus', length - 1),
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: Space.xs),
                  child: Text(
                    '$length',
                    style: type.body.copyWith(
                      color: palette.text,
                      fontFeatures: const [FontFeature.tabularFigures()],
                    ),
                  ),
                ),
                step('Longer', 'plus', length + 1),
              ],
            ),
            Text(
              'Strength: ${passwordStrength(passwordBits(spec, length))}',
              style: type.caption.copyWith(color: palette.textMuted),
            ),
          ],
        ),
        for (final note in notes) ...[
          const SizedBox(height: Space.xs),
          Text(note, style: type.caption.copyWith(color: palette.textFaint)),
        ],
      ],
    );
  }
}

/// A file an agent asks the vault to import, as Claktory found it: the
/// variable it goes in, its full path (hidden characters shown as codes,
/// never shortened), its size, when it changed and its fingerprint; where
/// it is when that holds keys; and why it can't be imported now.
class _ImportFile extends StatelessWidget {
  const _ImportFile(this.file);

  final SecretImport file;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final mono = type.caption.copyWith(fontFamily: TextStyles.mono);
    final sensitive = importSensitive(file.sensitive);
    final changed = DateTime.fromMillisecondsSinceEpoch(
      file.modifiedMs.toInt(),
    );
    return Container(
      padding: const EdgeInsets.all(Space.s),
      decoration: BoxDecoration(
        border: Border.all(color: palette.hairline),
        borderRadius: BorderRadius.circular(Radii.control),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            '${file.variable} (file)',
            style: mono.copyWith(color: palette.textMuted),
          ),
          const SizedBox(height: Space.xs),
          Text(
            importPath(file.path),
            style: type.body.copyWith(
              fontFamily: TextStyles.mono,
              color: palette.text,
            ),
          ),
          const SizedBox(height: Space.xs),
          Text(
            '${formatBytes(file.size)} · changed ${logTime(changed)} · '
            'fingerprint ${file.fingerprint}',
            style: type.caption.copyWith(color: palette.textFaint),
          ),
          if (sensitive != null) ...[
            const SizedBox(height: Space.xs),
            Text(
              sensitive,
              style: type.caption.copyWith(
                color: palette.danger,
                fontWeight: FontWeight.w500,
              ),
            ),
          ],
          if (file.problem.isNotEmpty) ...[
            const SizedBox(height: Space.xs),
            Text(
              file.problem,
              style: type.caption.copyWith(color: palette.danger),
            ),
          ],
        ],
      ),
    );
  }
}

/// The agent that asks had read a web page when it asked (asker_read_pipes:
/// since #346 only a page read through browser control marks an agent):
/// what it asks for may come from whoever wrote it. After a globe, as cards
/// say where a request may come from.
class _ReadOutside extends StatelessWidget {
  const _ReadOutside({required this.agent});

  final String agent;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Padding(
          padding: const EdgeInsets.only(top: 2),
          child: ExcludeSemantics(
            child: ExtensionGlyph(
              icon: 'globe',
              name: '',
              color: palette.textMuted,
              size: 12,
            ),
          ),
        ),
        const SizedBox(width: Space.xs + 2),
        Expanded(
          child: Text(
            '$agent had read a web page when it asked. Whoever wrote it '
            'could have led it to ask for this. Import only if you expected '
            'it.',
            style: type.body.copyWith(
              color: palette.text,
              fontWeight: FontWeight.w500,
            ),
          ),
        ),
      ],
    );
  }
}

/// A key Claktory made (SecretRequest.public_key): its public half, then
/// Open {host} where the agent gave one, and Copy key.
class _PublicKey extends StatefulWidget {
  const _PublicKey(this.request);

  final SecretRequest request;

  @override
  State<_PublicKey> createState() => _PublicKeyState();
}

class _PublicKeyState extends State<_PublicKey> {
  var _copied = false;

  @override
  Widget build(BuildContext context) {
    final request = widget.request;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        CodeBlock(request.publicKey, copy: false),
        const SizedBox(height: Space.s),
        CardRow(
          line: const CardLine(
            'Public key: safe to share, such as with GitHub or a server.',
          ),
          quiet: [
            if (opensLink(request))
              LinkDrag(
                url: Uri.parse(request.link),
                label: 'Open ${request.linkHost}',
                child: Button(
                  label: 'Open ${request.linkHost}',
                  filled: true,
                  onPressed: () =>
                      unawaited(openLink(context, Uri.parse(request.link))),
                ),
              ),
          ],
          primary: Button(
            label: _copied ? 'Copied' : 'Copy key',
            primary: true,
            onPressed: () async {
              await Clipboard.setData(ClipboardData(text: request.publicKey));
              if (mounted) setState(() => _copied = true);
            },
          ),
        ),
      ],
    );
  }
}

/// Choose from your secrets…: Search your secrets, focused, over the
/// person's own, those like the one asked for first ([secretsToChoose]); at
/// most 60% of the window high, scrolling.
class _SecretSearch extends StatefulWidget {
  const _SecretSearch({
    required this.wanted,
    required this.secrets,
    required this.choose,
  });

  final NewSecret wanted;
  final List<SecretInfo> secrets;
  final ValueChanged<SecretInfo> choose;

  @override
  State<_SecretSearch> createState() => _SecretSearchState();
}

class _SecretSearchState extends State<_SecretSearch> {
  final _query = TextEditingController();

  @override
  void dispose() {
    _query.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    return ConstrainedBox(
      constraints: BoxConstraints(
        maxHeight: MediaQuery.sizeOf(context).height * 0.6,
        maxWidth: 480,
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          TextField(
            controller: _query,
            autofocus: true,
            placeholder: 'Search your secrets',
            autocorrect: false,
            semanticsLabel: 'Search your secrets',
          ),
          const SizedBox(height: Space.s),
          Flexible(
            child: ListenableBuilder(
              listenable: _query,
              builder: (context, _) {
                final found = secretsToChoose(
                  widget.wanted,
                  widget.secrets,
                  query: _query.text,
                );
                if (found.isEmpty) {
                  return Padding(
                    padding: const EdgeInsets.all(Space.m),
                    child: Text(
                      'None of your secrets matches.',
                      style: type.body.copyWith(color: palette.textMuted),
                    ),
                  );
                }
                return ListView(
                  shrinkWrap: true,
                  children: [
                    for (final secret in found)
                      Semantics(
                        button: true,
                        child: Pressable(
                          onTap: () => widget.choose(secret),
                          builder: (context, hovered) => Container(
                            constraints: BoxConstraints(
                              minHeight: isPhoneLayout(context) ? 44 : 32,
                            ),
                            padding: const EdgeInsets.symmetric(
                              horizontal: Space.s,
                              vertical: Space.xs,
                            ),
                            decoration: BoxDecoration(
                              color: hovered ? palette.hover : null,
                              borderRadius: BorderRadius.circular(
                                Radii.control,
                              ),
                            ),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              mainAxisAlignment: MainAxisAlignment.center,
                              children: [
                                Text(
                                  proseCodes(secret.name),
                                  style: type.body.copyWith(
                                    color: palette.text,
                                  ),
                                ),
                                if (secret.variables.isNotEmpty)
                                  Text(
                                    'Sets ${_and([for (final variable in secret.variables) variable.name])}',
                                    style: type.caption.copyWith(
                                      color: palette.textMuted,
                                    ),
                                  ),
                              ],
                            ),
                          ),
                        ),
                      ),
                  ],
                );
              },
            ),
          ),
        ],
      ),
    );
  }
}
