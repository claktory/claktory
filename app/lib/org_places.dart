// An organization's Claktories as this device shows them: the page one
// shows when it lets this device in no longer, signing out of the
// organization here, and the organizations in Settings → This device.
import 'dart:async';

import 'package:flutter/widgets.dart';

import 'backend.dart' show Backend;
import 'claktory_identity.dart' show claktoryName;
import 'claktory_problem.dart';
import 'controls.dart';
import 'devices.dart' show thisDeviceKind;
import 'forms.dart' show FormFrame;
import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale;
import 'mobile/presentation.dart' show SheetAction, showActions;
import 'org/identity.dart';
import 'org/join_words.dart' show breakingAtDots;
import 'org/join_view.dart' show confirmRemoveOrg, signInToOrgAgain;
import 'protocol/factory/v1/factory.pb.dart' show ErrorCode;
import 'scope.dart';
import 'settings_view.dart' show SettingRow;

/// What one of an organization's Claktories shows once it turned this
/// device away; null for a Claktory of the person's own.
Widget? orgRefusalPage(Backend backend) {
  final target = backend.target;
  if (target == null || !target.ofOrg) return null;
  if (backend.refusedFor == ErrorCode.ERROR_CODE_NO_GRANT) {
    return OrgNoAccessPage(backend: backend);
  }
  return OrgSignInAgainPage(backend: backend);
}

/// "You don't have access to Sales": the organization gives its person
/// nothing there now. Shown while the organization is asked which of its
/// Claktories this device may enter; once it answers, the tile goes, or
/// connects again.
class OrgNoAccessPage extends StatelessWidget {
  const OrgNoAccessPage({super.key, required this.backend});

  final Backend backend;

  @override
  Widget build(BuildContext context) => ClaktoryProblemPage(
    title: "You don't have access to ${claktoryName(backend)}",
    body: [
      _Where(backend.target?.orgDomain ?? ''),
      ProblemText(
        'An admin at ${backend.target?.orgName ?? ''} can give you access.',
      ),
    ],
  );
}

/// "Sign in to Acme again": the organization no longer takes this device's
/// pass (it ran out, or the device was removed there). Signing in again
/// makes a new key and pass; removing it signs this device out of the
/// organization.
class OrgSignInAgainPage extends StatelessWidget {
  const OrgSignInAgainPage({super.key, required this.backend});

  final Backend backend;

  @override
  Widget build(BuildContext context) {
    final target = backend.target!;
    final org = target.orgName;
    final identity = AppScope.scope(context).connections.orgs.of(target.org);
    return ClaktoryProblemPage(
      title: 'Sign in to $org again',
      body: [
        _Where(target.orgDomain),
        ProblemText(
          "$org no longer accepts this $thisDeviceKind's sign-in. Sign in "
          'again to keep using its Claktories.',
        ),
      ],
      quiet: [
        if (identity != null)
          ProblemAction(
            'Remove from this $thisDeviceKind…',
            () => unawaited(confirmRemoveOrg(context, identity)),
          ),
      ],
      primary: identity == null
          ? null
          : ProblemAction(
              'Sign in again',
              () => unawaited(signInToOrgAgain(context, identity)),
            ),
    );
  }
}

/// Where an organization is ("acme.com"), under a page's title, as its
/// name is only its link's word.
class _Where extends StatelessWidget {
  const _Where(this.domain);

  final String domain;

  @override
  Widget build(BuildContext context) => Text(
    domain,
    style: TextStyles.caption.copyWith(color: Palette.of(context).textMuted),
  );
}

/// Asks before signing this device out of [identity]'s organization: on a
/// phone in the system's alert, its Sign out in red.
Future<void> confirmSignOutOfOrg(
  BuildContext context,
  OrgIdentity identity,
) async {
  if (!isPhoneLayout(context)) {
    return showModal(
      context,
      (context, close) =>
          SignOutOfOrgQuestion(identity: identity, close: close),
    );
  }
  final words = SignOutOfOrgQuestion.wordsFor(
    identity,
    moved: AppScope.scope(context).connections.orgs.linkMoved(identity.org),
  );
  final yes =
      await showActions<bool>(
        context,
        title: words.title,
        message: words.body,
        actions: const [SheetAction('Sign out', true, destructive: true)],
      ) ??
      false;
  if (yes && context.mounted) {
    await AppScope.scope(context).connections.signOutOf(identity.org);
  }
}

/// "Sign out of Acme on this Mac?": its Claktories go from this device,
/// and nothing in them changes. Only an admin removes the person from the
/// organization.
class SignOutOfOrgQuestion extends StatefulWidget {
  const SignOutOfOrgQuestion({
    super.key,
    required this.identity,
    required this.close,
    this.onCancel,
  });

  final OrgIdentity identity;

  /// Once signed out, or on Cancel without [onCancel].
  final VoidCallback close;

  /// Cancel, back to where it was asked from.
  final VoidCallback? onCancel;

  /// Its title and what it says.
  /// [moved]: its link now answers for another organization, so it's
  /// named by the address it was joined at.
  static ({String title, String body}) wordsFor(
    OrgIdentity identity, {
    bool moved = false,
  }) {
    if (moved) {
      final address = identity.link.host;
      return (
        title: 'Sign out of $address on this $thisDeviceKind?',
        body:
            'This $thisDeviceKind forgets $address, and nothing changes '
            'there. To join an organization again, use Join an organization '
            'with its address.',
      );
    }
    final org = identity.answer.shownName;
    return (
      title: 'Sign out of $org on this $thisDeviceKind?',
      body:
          "$org's Claktories (${identity.answer.shownDomain}) are removed "
          'from this $thisDeviceKind, and nothing in them changes. To come '
          "back, open $org's link and sign in again. An admin may need to "
          'allow this $thisDeviceKind again.',
    );
  }

  @override
  State<SignOutOfOrgQuestion> createState() => _SignOutOfOrgQuestionState();
}

class _SignOutOfOrgQuestionState extends State<SignOutOfOrgQuestion> {
  String? _error;
  var _signingOut = false;

  Future<void> _signOut() async {
    setState(() {
      _signingOut = true;
      _error = null;
    });
    try {
      await AppScope.scope(context).connections.signOutOf(widget.identity.org);
      if (mounted) widget.close();
    } catch (error) {
      if (mounted) {
        setState(() {
          _signingOut = false;
          _error = "Couldn't sign out: $error";
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final words = SignOutOfOrgQuestion.wordsFor(
      widget.identity,
      moved: AppScope.scope(context).connections.orgs
          .linkMoved(widget.identity.org),
    );
    return FormFrame(
      title: words.title,
      body: words.body,
      fields: const [],
      error: _error,
      submitLabel: 'Sign out',
      onSubmit: _signingOut ? null : () => unawaited(_signOut()),
      onCancel: widget.onCancel ?? widget.close,
    );
  }
}

/// The organizations this device is in, in Settings → This device, under
/// the Claktory account: each with the email it joined with and Sign out
/// of it. Nothing while it's in none.
class OrgAccountRows extends StatelessWidget {
  const OrgAccountRows({super.key});

  @override
  Widget build(BuildContext context) {
    final orgs = AppScope.scope(context).connections.orgs;
    return ListenableBuilder(
      listenable: orgs,
      builder: (context, _) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final identity in orgs.all)
            _OrgAccountRow(key: ValueKey(identity.org), identity: identity),
        ],
      ),
    );
  }
}

class _OrgAccountRow extends StatelessWidget {
  const _OrgAccountRow({super.key, required this.identity});

  final OrgIdentity identity;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    // Its link now answers for another organization: named by the address
    // it was joined at, since nothing the new one says is taken.
    final moved = AppScope.scope(context).connections.orgs
        .linkMoved(identity.org);
    final org = moved ? identity.link.host : identity.answer.shownName;
    final where = identity.answer.shownDomain;
    final said = switch (identity.state) {
      _ when moved => 'Now a different organization',
      OrgState.admitted when identity.email.isNotEmpty =>
        '$where · ${identity.email} · Signed in with Google',
      OrgState.admitted => '$where · Signed in with Google',
      OrgState.waiting =>
        '$where · Waiting for $org to allow this $thisDeviceKind',
    };
    final status = Text(
      breakingAtDots(said),
      style: TypeScale.of(context).body.copyWith(color: palette.textMuted),
    );
    final words = moved
        ? Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              status,
              const SizedBox(height: Space.xs),
              Text(
                '$org now belongs to a different organization than the one '
                'this $thisDeviceKind joined, so this $thisDeviceKind '
                "doesn't connect to it. To join again, sign out first.",
                style: TextStyles.caption.copyWith(color: palette.textMuted),
              ),
            ],
          )
        : status;
    final signOut = Button(
      label: 'Sign out of $org…',
      onPressed: () => unawaited(confirmSignOutOfOrg(context, identity)),
    );
    return SettingRow(
      label: org,
      // Its words over Sign out wherever beside them either would be
      // squeezed into a few words a line: a phone, a narrow pane, large
      // text.
      child: LayoutBuilder(
        builder: (context, constraints) {
          final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
          return isPhoneLayout(context) ||
                  constraints.maxWidth < 320 * (scale < 1 ? 1 : scale)
              ? Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    words,
                    const SizedBox(height: Space.s),
                    signOut,
                  ],
                )
              : Row(
                  children: [
                    Expanded(child: words),
                    const SizedBox(width: Space.m),
                    signOut,
                  ],
                );
        },
      ),
    );
  }
}
