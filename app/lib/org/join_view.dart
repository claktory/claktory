// Joining an organization from Add a Claktory: its link looked up, Join,
// Google's sheet, and what the organization answered, as states of the
// dialog; the waiting page, shown in the content until an admin lets
// this device in; and You're in, until the organization gives its person
// a Claktory.
import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';

import '../connect_step.dart' show asksToConnect;
import '../claktory_problem.dart'
    show ClaktoryProblemPage, ProblemAction, ProblemText;
import '../controls.dart' show Button, ModalWidth, WorkingWave, showModal;
import '../device_kind.dart' show thisDeviceNameForHello, thisPlatformForHello;
import '../devices.dart' show AddClaktoryFrame, QuietLink, thisDeviceKind;
import '../forms.dart' show FormFrame;
import '../identity.dart';
import '../mobile/metrics.dart' show TypeScale;
import '../mobile/presentation.dart' show SheetAction, showActions;
import '../scope.dart';
import '../tunnel_client.dart' show RustTunnels;
import 'enroll.dart';
import 'google_button.dart';
import 'google_sign_in.dart';
import 'identities.dart';
import 'identity.dart';
import 'join_words.dart';
import 'rust_link.dart';

/// How this device enrolls: the app's link client, and its name and system
/// as its Hellos tell them. The link's Rust is loaded first: a device that
/// hasn't opened a tunnel yet (a phone with no Claktory) hasn't loaded it.
Future<Enrollment> deviceEnrollment(OrgIdentities identities) async {
  await RustTunnels.load();
  return Enrollment(
    link: const RustOrgLink(),
    identities: identities,
    deviceName: await thisDeviceNameForHello(),
    platform: await thisPlatformForHello(),
  );
}

/// Opens Join for [identity]'s organization again, its account filled in:
/// "Sign in again" when the organization no longer accepts this device's
/// sign-in. Signing in makes a new key, which replaces the old one.
Future<void> signInToOrgAgain(BuildContext context, OrgIdentity identity) =>
    showModal(
      context,
      (context, close) => OrgJoinDialog(
        answer: identity.answer,
        loginHint: identity.email,
        close: close,
      ),
    );

/// [OrgJoin] as a dialog of its own, at Join.
class OrgJoinDialog extends StatelessWidget implements ModalWidth {
  const OrgJoinDialog({
    super.key,
    required this.answer,
    required this.close,
    this.loginHint,
  });

  final LinkAnswer answer;
  final String? loginHint;
  final VoidCallback close;

  @override
  double get modalWidth => 460;

  @override
  Widget build(BuildContext context) =>
      OrgJoin(answer: answer, loginHint: loginHint, close: close);
}

enum _Stage {
  /// Asking the link which organization it is.
  lookingUp,

  /// Join, with Sign in with Google.
  join,

  /// Google's sheet is open.
  signingIn,

  /// Google answered; the organization's Claktory hasn't yet.
  enrolling,

  /// It didn't get in: [_OrgJoinState._problem].
  problem,
}

/// Joining one organization, as Add a Claktory's states: from its [link]
/// (looked up first) or its known [answer] (straight to Join). Admitted or
/// waiting, the organization opens ([OrgIdentities.open]) and [close]
/// closes the dialog; [back] goes back to the code field, with why the
/// link didn't answer when it didn't.
class OrgJoin extends StatefulWidget {
  const OrgJoin({
    super.key,
    required this.close,
    this.link,
    this.answer,
    this.loginHint,
    this.back,
    this.offersBack = true,
    this.opened,
    this.lookUp = lookUpOrg,
    this.enrollment = deviceEnrollment,
  }) : assert((link == null) != (answer == null));

  final Uri? link;
  final LinkAnswer? answer;

  /// The account to fill in Google's chooser with.
  final String? loginHint;
  final VoidCallback close;
  final void Function(LinkFailure? failure)? back;

  /// Whether Join offers ‹ Back to [back]: not when a link opened it
  /// straight, where [back] only takes a link that answered no
  /// organization.
  final bool offersBack;

  /// Told as the organization opens (joined, waiting, or joined here
  /// before), just before it closes.
  final VoidCallback? opened;
  final Future<LinkAnswer> Function(Uri link) lookUp;
  final Future<Enrollment> Function(OrgIdentities identities) enrollment;

  @override
  State<OrgJoin> createState() => _OrgJoinState();
}

class _OrgJoinState extends State<OrgJoin> {
  late var _stage = widget.answer == null ? _Stage.lookingUp : _Stage.join;
  late LinkAnswer? _answer = widget.answer;
  late String? _hint = widget.loginHint;
  JoinProblem? _problem;

  /// Counts the steps begun: one cancelled, or begun again, has its answer
  /// dropped.
  var _attempt = 0;

  @override
  void initState() {
    super.initState();
    if (widget.link case final link?) unawaited(_lookUp(link));
  }

  @override
  void dispose() {
    if (_stage == _Stage.signingIn) unawaited(cancelGoogleSignIn());
    _attempt++;
    super.dispose();
  }

  Future<void> _lookUp(Uri link) async {
    final attempt = ++_attempt;
    final LinkAnswer answer;
    try {
      answer = await widget.lookUp(link);
    } on LinkFailure catch (failure) {
      if (mounted && attempt == _attempt) widget.back?.call(failure);
      return;
    }
    if (!mounted || attempt != _attempt) return;
    final orgs = AppScope.scope(context).connections.orgs;
    // Already joined here: its group, admitted or waiting.
    if (orgs.of(answer.org) case final kept?) {
      orgs.open(kept);
      widget.opened?.call();
      widget.close();
      return;
    }
    setState(() {
      _answer = answer;
      _stage = _Stage.join;
    });
  }

  Future<void> _signIn() async {
    final answer = _answer;
    if (answer == null || _stage == _Stage.signingIn) return;
    final attempt = ++_attempt;
    bool current() => mounted && attempt == _attempt;
    setState(() {
      _stage = _Stage.signingIn;
      _problem = null;
    });
    final orgs = AppScope.scope(context).connections.orgs;
    final Joined joined;
    try {
      final enrollment = await widget.enrollment(orgs);
      joined = await enrollment.join(
        answer,
        loginHint: _hint,
        wanted: () {
          if (!current()) return false;
          setState(() => _stage = _Stage.enrolling);
          return true;
        },
      );
    } on SignInCancelled {
      if (current()) setState(() => _stage = _Stage.join);
      return;
    } on SignInFailed catch (failure) {
      if (current()) _show(signInProblem(failure.message));
      return;
    } on OrgStoreFailure {
      if (current()) {
        _show(keepProblem(org: answer.shownName, device: thisDeviceKind));
      }
      return;
    } catch (error) {
      // Anything else on this device's side (its Rust not loading, say):
      // said, never left on the sign-in step.
      debugPrint('joining ${answer.shownName}: $error');
      if (current()) {
        _show(hereProblem(org: answer.shownName, device: thisDeviceKind));
      }
      return;
    }
    switch (joined) {
      // Kept either way, since the organization enrolled it; shown only
      // while this join is still wanted.
      case Admitted(:final identity) || Waiting(:final identity):
        if (current()) {
          orgs.open(identity);
          widget.opened?.call();
          widget.close();
        }
      case Refused(:final code, :final email):
        if (current()) {
          _show(
            joinProblem(
              code,
              org: answer.shownName,
              device: thisDeviceKind,
              email: email,
            ),
          );
        }
    }
  }

  void _show(JoinProblem problem) => setState(() {
    _problem = problem;
    _stage = _Stage.problem;
  });

  /// Back to Join from Google's sheet or the organization's answer. The
  /// sheet closes where the platform can close it, and a token it still
  /// gives goes nowhere. Once the organization has the request, what it
  /// answers is kept (it enrolled this device) but not opened.
  void _stop() {
    if (_stage == _Stage.signingIn) unawaited(cancelGoogleSignIn());
    setState(() {
      _attempt++;
      _stage = _Stage.join;
    });
  }

  void _act(JoinAction action) {
    switch (action) {
      case JoinAction.tryAgain:
        setState(() => _stage = _Stage.join);
      case JoinAction.anotherAccount:
        _hint = null;
        unawaited(_signIn());
      case JoinAction.close:
        widget.close();
    }
  }

  @override
  Widget build(BuildContext context) {
    final answer = _answer;
    final problem = _problem;
    if (_stage == _Stage.lookingUp || answer == null) {
      return AddClaktoryFrame(
        title: 'Add a Claktory with a code',
        body: null,
        fields: [
          _WorkingText(breakingAtDots('Looking up ${widget.link?.host}…')),
        ],
        quiet: const [],
        onCancel: () {
          _attempt++;
          widget.back?.call(null);
        },
        primary: null,
        onPrimary: null,
      );
    }
    final name = answer.shownName;
    if (_stage == _Stage.problem && problem != null) {
      return AddClaktoryFrame(
        title: problem.title,
        subtitle: breakingAtDots(answer.shownDomain),
        body: problem.body,
        fields: const [],
        quiet: const [],
        onCancel: problem.cancel ? widget.close : null,
        primary: problem.primary,
        onPrimary: () => _act(problem.action),
      );
    }
    final inBrowser =
        defaultTargetPlatform == TargetPlatform.windows ||
        defaultTargetPlatform == TargetPlatform.linux;
    // On an iPhone and an iPad, iOS's own alert and Google's sheet cover
    // the app while it's open.
    final sheetCovers =
        defaultTargetPlatform == TargetPlatform.iOS ||
        defaultTargetPlatform == TargetPlatform.android;
    if (_stage == _Stage.signingIn && !sheetCovers) {
      return AddClaktoryFrame(
        title: inBrowser
            ? 'Finish signing in with Google in your browser'
            : 'Finish signing in with Google',
        body: null,
        fields: const [],
        quiet: const [],
        onCancel: _stop,
        primary: null,
        onPrimary: null,
      );
    }
    final busy = _stage != _Stage.join;
    final back = widget.back;
    return AddClaktoryFrame(
      title: 'Join $name',
      subtitle: breakingAtDots(answer.shownDomain),
      body: joinBody(answer).text,
      bodyStrong: joinBody(answer).strong,
      fields: [if (_stage == _Stage.enrolling) _WorkingText('Joining $name…')],
      quiet: [
        if (back != null && widget.offersBack && !busy)
          QuietLink(label: '‹ Back', onTap: () => back(null)),
      ],
      onCancel: busy ? _stop : widget.close,
      primary: GoogleSignInButton.label,
      onPrimary: busy ? null : () => unawaited(_signIn()),
      primaryButton: GoogleSignInButton(
        onPressed: busy ? null : () => unawaited(_signIn()),
      ),
    );
  }
}

/// A line saying what's under way, the working wave behind it.
class _WorkingText extends StatelessWidget {
  const _WorkingText(this.text);

  final String text;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Align(
      alignment: AlignmentDirectional.centerStart,
      child: Stack(
        children: [
          Positioned.fill(
            child: WorkingWave(color: palette.textFaint, radius: Radii.control),
          ),
          Padding(
            padding: const EdgeInsets.symmetric(
              horizontal: Space.s,
              vertical: Space.xs,
            ),
            child: Text(
              text,
              style: TypeScale.of(context).body
                  .copyWith(color: palette.textMuted),
            ),
          ),
        ],
      ),
    );
  }
}

/// An organization's page: as a problem page on a phone (its screen, or
/// a sheet); elsewhere in a card, where the words scroll under a title
/// that goes with them and the buttons stay at the foot, in sight at the
/// largest text.
class _OrgPage extends StatelessWidget {
  const _OrgPage({
    required this.title,
    this.body = const [],
    this.quiet = const [],
    this.primary,
  });

  final String title;
  final List<Widget> body;
  final List<ProblemAction> quiet;
  final ProblemAction? primary;

  @override
  Widget build(BuildContext context) {
    if (isPhoneLayout(context)) {
      return ClaktoryProblemPage(
        title: title,
        body: body,
        quiet: quiet,
        primary: this.primary,
      );
    }
    final palette = Palette.of(context);
    final primary = this.primary;
    return Padding(
      padding: const EdgeInsets.all(Space.xl),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Flexible(
            child: SingleChildScrollView(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Semantics(
                    header: true,
                    child: Text(
                      title,
                      style: TypeScale.of(context).title
                          .copyWith(color: palette.text),
                    ),
                  ),
                  for (final part in body) ...[
                    const SizedBox(height: Space.s),
                    part,
                  ],
                ],
              ),
            ),
          ),
          const SizedBox(height: Space.xl),
          Wrap(
            alignment: WrapAlignment.end,
            spacing: Space.s,
            runSpacing: Space.s,
            children: [
              for (final action in quiet)
                Button(label: action.label, onPressed: action.onPressed),
              if (primary != null)
                Button(
                  label: primary.label,
                  primary: true,
                  onPressed: primary.onPressed,
                ),
            ],
          ),
        ],
      ),
    );
  }
}

/// While [identity]'s organization hasn't let this device in yet: what it
/// waits for, asking again (org.status) every [every] while it shows.
/// Allowed, the organization opens by itself ([OrgIdentities.open]);
/// refused, the page says so, with the way out.
class OrgWaitingPage extends StatefulWidget {
  const OrgWaitingPage({
    super.key,
    required this.identity,
    this.enrollment = deviceEnrollment,
    this.every = const Duration(seconds: 30),
  });

  final OrgIdentity identity;
  final Future<Enrollment> Function(OrgIdentities identities) enrollment;
  final Duration every;

  @override
  State<OrgWaitingPage> createState() => _OrgWaitingPageState();
}

/// What the organization's Claktory answers a device it won't let in.
const _notAllowed = {'not_admitted', 'revoked', 'removed'};

class _OrgWaitingPageState extends State<OrgWaitingPage> {
  var _refused = false;

  /// The organization asks for a step only a later version knows.
  var _updateNeeded = false;
  var _asking = false;
  Timer? _timer;
  Enrollment? _enrollment;

  @override
  void initState() {
    super.initState();
    _timer = Timer.periodic(widget.every, (_) => unawaited(_ask()));
    WidgetsBinding.instance.addPostFrameCallback((_) => unawaited(_ask()));
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  Future<void> _ask() async {
    if (_asking || _refused || _updateNeeded || !mounted) return;
    _asking = true;
    try {
      final orgs = AppScope.scope(context).connections.orgs;
      final identity = orgs.of(widget.identity.org);
      if (identity == null) return;
      final enrollment = _enrollment ??= await widget.enrollment(orgs);
      final Joined joined;
      try {
        joined = await enrollment.status(identity);
      } on OrgStoreFailure {
        return;
      }
      if (!mounted) return;
      switch (joined) {
        case Admitted(:final identity):
          orgs.open(identity);
        case Refused(:final code) when _notAllowed.contains(code):
          _timer?.cancel();
          setState(() => _refused = true);
        case Refused(code: updateNeeded):
          _timer?.cancel();
          setState(() => _updateNeeded = true);
        case Waiting() || Refused():
          break;
      }
    } finally {
      _asking = false;
    }
  }

  @override
  Widget build(BuildContext context) {
    final identity = widget.identity;
    final name = identity.answer.shownName;
    final device = thisDeviceKind;
    if (_refused) {
      return _OrgPage(
        title: "$name didn't allow this $device",
        body: [
          Text(
            breakingAtDots(identity.answer.shownDomain),
            style: TypeScale.of(context).caption
                .copyWith(color: Palette.of(context).textMuted),
          ),
          ProblemText(
            'If you think it should be allowed, ask an admin at $name.',
          ),
        ],
        primary: ProblemAction(
          'Remove from this $device',
          () => unawaited(removeOrg(context, identity)),
        ),
      );
    }
    final caption = TypeScale.of(context).caption
        .copyWith(color: Palette.of(context).textMuted);
    final remove = ProblemAction(
      'Remove from this $device…',
      () => unawaited(confirmRemoveOrg(context, identity)),
    );
    if (_updateNeeded) {
      final words = joinProblem(updateNeeded, org: name, device: device);
      return _OrgPage(
        title: words.title,
        body: [
          Text(breakingAtDots(identity.answer.shownDomain), style: caption),
          ProblemText(words.body),
        ],
        quiet: [remove],
      );
    }
    return _OrgPage(
      title: 'Waiting for $name to allow this $device',
      body: [
        Text(breakingAtDots(identity.answer.shownDomain), style: caption),
        ProblemText(
          'An admin at $name needs to allow it. $name opens here by itself '
          'once they do, so you can ${touchFirst(context) ? 'leave' : 'close'} '
          'Claktory meanwhile.',
        ),
        if (identity.email.isNotEmpty)
          Text(
            breakingAtDots('Signed in as ${identity.email}'),
            style: caption,
          ),
      ],
      quiet: [remove],
    );
  }
}

/// Once [identity]'s organization has let this device in but given its
/// person no Claktory yet: what comes next, and who's signed in. Its first
/// Claktory opens by itself once the organization gives it.
class OrgInPage extends StatelessWidget {
  const OrgInPage({super.key, required this.identity});

  final OrgIdentity identity;

  @override
  Widget build(BuildContext context) {
    final name = identity.answer.shownName;
    final caption = TypeScale.of(context).caption
        .copyWith(color: Palette.of(context).textMuted);
    return _OrgPage(
      title: "You're in $name",
      body: [
        Text(breakingAtDots(identity.answer.shownDomain), style: caption),
        ProblemText(
          'An admin at $name will give you a Claktory to work in. It opens '
          "here once it's ready. You can "
          "${touchFirst(context) ? 'leave' : 'close'} Claktory meanwhile.",
        ),
        if (identity.email.isNotEmpty)
          Text(
            breakingAtDots('Signed in as ${identity.email}'),
            style: caption,
          ),
      ],
      quiet: [
        ProblemAction(
          'Remove from this $thisDeviceKind…',
          () => unawaited(confirmRemoveOrg(context, identity)),
        ),
      ],
    );
  }
}

/// Shows [identity]'s organization in a dialog of its own, where there's
/// no content to show it in, as tall as its words, up to the window's
/// height, then scrolling (the largest text): its waiting page while it
/// keeps this device waiting, then You're in until it gives a Claktory.
/// The dialog closes once it gives one (which then opens), or once the
/// organization is removed from this device.
Future<void> showOrgWaiting(
  BuildContext context,
  OrgIdentity identity, {
  Future<Enrollment> Function(OrgIdentities identities) enrollment =
      deviceEnrollment,
}) => showModal(
  context,
  (context, close) => IntrinsicHeight(
    child: _OrgDialog(identity: identity, enrollment: enrollment, close: close),
  ),
);

/// The organization a device with nothing else shows, in place of
/// Connect to your Claktory ([asksToConnect]): its only place, while every
/// organization it joined keeps it waiting or gives it nothing to open.
/// Null once there's anything else.
OrgIdentity? orgOnly(BuildContext context) {
  if (!asksToConnect(context)) return null;
  final orgs = AppScope.scope(context).connections.orgs;
  final all = orgs.all;
  if (all.isEmpty || !all.every((identity) => orgHasNothing(orgs, identity))) {
    return null;
  }
  return all.first;
}

/// Whether [identity]'s organization has nothing to open on this device
/// yet: it keeps it waiting, or hasn't given (or said) anywhere to go.
bool orgHasNothing(OrgIdentities orgs, OrgIdentity identity) =>
    identity.state == OrgState.waiting ||
    (orgs.placesOf(identity.org)?.places.isEmpty ?? true);

/// [orgOnly]'s page as the window's card, where a dialog would have
/// nothing under it to go back to: as the dialog looks, which Esc and a
/// click around it don't close. It goes once the organization gives a
/// Claktory (which then shows) or is removed.
class OrgStep extends StatelessWidget {
  const OrgStep({
    super.key,
    required this.identity,
    this.enrollment = deviceEnrollment,
  });

  final OrgIdentity identity;
  final Future<Enrollment> Function(OrgIdentities identities) enrollment;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final narrow = MediaQuery.sizeOf(context).width < 400;
    // On the canvas, as Connect's step whose place it takes: the empty
    // window behind would show a Claktory this device doesn't have.
    return ColoredBox(
      color: palette.canvas,
      child: Center(
        child: Container(
          width: 480,
          margin: EdgeInsets.all(narrow ? Space.l : Space.xl),
          padding: EdgeInsets.all(narrow ? 20 : Space.xl),
          decoration: BoxDecoration(
            color: palette.canvas,
            borderRadius: BorderRadius.circular(Radii.floating),
            border: Border.all(color: palette.hairline),
            boxShadow: floatingShadow,
          ),
          child: IntrinsicHeight(
            child: _OrgDialog(
              key: ValueKey(identity.org),
              identity: identity,
              enrollment: enrollment,
            ),
          ),
        ),
      ),
    );
  }
}

class _OrgDialog extends StatefulWidget {
  const _OrgDialog({
    super.key,
    required this.identity,
    required this.enrollment,
    this.close,
  });

  final OrgIdentity identity;
  final Future<Enrollment> Function(OrgIdentities identities) enrollment;

  /// Closes its dialog; null in [OrgStep], which goes by itself.
  final VoidCallback? close;

  @override
  State<_OrgDialog> createState() => _OrgDialogState();
}

class _OrgDialogState extends State<_OrgDialog> {
  OrgIdentities? _orgs;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final orgs = AppScope.scope(context).connections.orgs;
    if (identical(orgs, _orgs)) return;
    _orgs?.removeListener(_changed);
    _orgs = orgs..addListener(_changed);
    _closeIfDone();
  }

  @override
  void dispose() {
    _orgs?.removeListener(_changed);
    super.dispose();
  }

  void _changed() {
    if (!_closeIfDone() && mounted) setState(() {});
  }

  /// Closes the dialog once there's nothing left for it to say.
  bool _closeIfDone() {
    final orgs = _orgs!;
    final org = widget.identity.org;
    final identity = orgs.of(org);
    final gone =
        identity == null ||
        (identity.state == OrgState.admitted &&
            (orgs.placesOf(org)?.places.isNotEmpty ?? false));
    if (gone) {
      WidgetsBinding.instance.addPostFrameCallback((_) => widget.close?.call());
    }
    return gone;
  }

  @override
  Widget build(BuildContext context) {
    final identity = _orgs?.of(widget.identity.org) ?? widget.identity;
    return identity.state == OrgState.waiting
        ? OrgWaitingPage(identity: identity, enrollment: widget.enrollment)
        : OrgInPage(identity: identity);
  }
}

/// Removes [identity]'s organization from this device: its key, its pass
/// and its Claktories, with what this device kept of them.
Future<void> removeOrg(BuildContext context, OrgIdentity identity) =>
    AppScope.scope(context).connections.signOutOf(identity.org);

/// "Remove Acme from this Mac?", then removes it.
Future<void> confirmRemoveOrg(
  BuildContext context,
  OrgIdentity identity,
) async {
  final name = identity.answer.shownName;
  final where = identity.answer.shownDomain;
  final device = thisDeviceKind;
  final title = 'Remove $name from this $device?';
  final body = identity.state == OrgState.waiting
      ? 'This $device stops waiting for $name ($where). To join later, '
            "open $name's link and sign in again."
      : "$name's Claktories ($where) are removed from this $device, and "
            "nothing in them changes. To come back, open $name's link and "
            'sign in again. An admin may need to allow this $device again.';
  var yes = false;
  if (isPhoneLayout(context)) {
    yes =
        await showActions<bool>(
          context,
          title: title,
          message: body,
          actions: const [SheetAction('Remove', true, destructive: true)],
        ) ??
        false;
  } else {
    await showModal(
      context,
      (context, close) => FormFrame(
        title: title,
        body: body,
        fields: const [],
        error: null,
        submitLabel: 'Remove',
        onSubmit: () {
          yes = true;
          close();
        },
        onCancel: close,
      ),
    );
  }
  if (yes && context.mounted) await removeOrg(context, identity);
}

/// What Join asks for: the Google account by the organization's domain,
/// bold ("Sign in with your **acme.com** Google account."), so the person
/// picks the right one; only where the link vouches for it (its host is
/// that domain or under it), since a claimed domain shown unvouched would
/// steer them into a look-alike. Else any Google account.
({String text, String? strong}) joinBody(LinkAnswer answer) {
  final domain = answer.domain.toLowerCase();
  if (domain.isEmpty || answer.shownDomain != domain) {
    return (text: 'Sign in with your Google account.', strong: null);
  }
  final strong = breakingAtDots(domain);
  return (text: 'Sign in with your $strong Google account.', strong: strong);
}
