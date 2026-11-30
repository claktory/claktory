import 'package:flutter/widgets.dart';

import '../backend.dart';
import '../controls.dart';
import '../identity.dart';
import '../mobile/input.dart' show InputKind;
import '../mobile/metrics.dart' show TypeScale;
import '../protocol/factory/v1/factory.pb.dart';
import '../scope.dart';

/// Its anchor in Settings, for search and links.
const signupEmailAnchor = 'signup-email';

/// The email agents make website accounts with, in Settings → Claktory's
/// browser: empty, the Claktory account's, which its placeholder shows.
class SignupEmail extends StatefulWidget {
  const SignupEmail({super.key, required this.workspace});

  final Workspace workspace;

  @override
  State<SignupEmail> createState() => _SignupEmailState();
}

class _SignupEmailState extends State<SignupEmail> {
  late final _email = TextEditingController(
    text: widget.workspace.settings.signupEmail,
  );
  late var _shown = widget.workspace.settings.signupEmail;
  String? _refusal;
  var _saving = false;

  @override
  void didUpdateWidget(SignupEmail old) {
    super.didUpdateWidget(old);
    // The backend's, unless the person is editing it.
    final email = widget.workspace.settings.signupEmail;
    if (email == _shown) return;
    if (_email.text.trim() == _shown.trim()) _email.text = email;
    _shown = email;
  }

  @override
  void dispose() {
    _email.dispose();
    super.dispose();
  }

  bool get _changed =>
      _email.text.trim() != widget.workspace.settings.signupEmail;

  Future<void> _save() async {
    if (_saving || !_changed) return;
    setState(() {
      _saving = true;
      _refusal = null;
    });
    try {
      await AppScope.of(context)
          .updateSettings(UpdateSettings(signupEmail: _email.text.trim()));
    } on RequestFailure catch (failure) {
      if (mounted) setState(() => _refusal = failure.message);
    }
    if (mounted) setState(() => _saving = false);
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final account = widget.workspace.account.email;
    final field = TextField(
      controller: _email,
      placeholder: account.isEmpty ? 'you@example.com' : account,
      semanticsLabel: 'Email for sign-ups',
      kind: InputKind.email,
      onSubmitted: (_) => _save(),
    );
    final save = Button(label: 'Save', onPressed: _saving ? null : _save);
    final phone = isPhoneLayout(context);
    return ListenableBuilder(
      listenable: _email,
      builder: (context, _) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (phone) ...[
            field,
            if (_changed) ...[
              const SizedBox(height: Space.s),
              Align(alignment: Alignment.centerLeft, child: save),
            ],
          ] else
            Row(
              children: [
                SizedBox(width: 280, child: field),
                if (_changed) ...[const SizedBox(width: Space.m), save],
              ],
            ),
          if (_refusal case final refusal?) ...[
            const SizedBox(height: Space.xs),
            Text(refusal, style: type.caption.copyWith(color: palette.danger)),
          ],
          const SizedBox(height: Space.xs),
          Text(
            'Agents use this email when they make website accounts for you. '
            "Leave it empty to use your Claktory account's email.",
            style: type.caption.copyWith(color: palette.textMuted),
          ),
        ],
      ),
    );
  }
}
