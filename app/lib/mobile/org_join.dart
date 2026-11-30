// Joining an organization on a phone: its link pasted (or scanned) where a
// pairing code goes, then Join as a screen of its own, the organization's
// name and Sign in with Google full width at the foot, under the thumb.
// Google's sheet covers the app while it's open (iOS asks first); what the
// organization answers then: in, waiting for an admin, or why not.
import 'dart:async';

import 'package:flutter/widgets.dart';

import '../controls.dart';
import '../devices.dart' show thisDeviceKind;
import '../identity.dart';
import '../org/enroll.dart';
import '../org/google_button.dart';
import '../org/google_sign_in.dart';
import '../org/identities.dart';
import '../org/identity.dart';
import '../org/join_view.dart' show deviceEnrollment, joinBody;
import '../org/join_words.dart';
import '../scope.dart';
import 'haptics.dart';
import 'metrics.dart';
import 'scroll_foot.dart';

/// Why [link] didn't answer, under the code field: not an organization's,
/// or not reached.
String linkFailureText(Uri link, LinkFailure failure) => failure.unreachable
    ? "Can't reach ${link.host}. Check your connection and try again."
    : "That's not a Claktory code or an organization's link.";

enum _Stage {
  /// Asking the link which organization it is.
  lookingUp,

  /// Join, with Sign in with Google.
  join,

  /// Google's sheet is open, over the app.
  signingIn,

  /// Google answered; the organization's Claktory hasn't yet.
  enrolling,

  /// It didn't get in: [_PhoneOrgJoinState._problem].
  problem,
}

/// Joining the organization at [link], on a phone. [back] returns to the
/// code field, with why the link didn't answer when it didn't; [joined]
/// once the organization let this device in or put it in line, the
/// identity kept and opened ([OrgIdentities.open]); [close] when the person
/// is done here (a refusal's Close).
class PhoneOrgJoin extends StatefulWidget {
  const PhoneOrgJoin({
    super.key,
    required this.link,
    required this.back,
    required this.joined,
    required this.close,
    this.lookUp = lookUpOrg,
    this.enrollment = deviceEnrollment,
    this.answer,
  });

  final Uri link;

  /// What [link] answered, when it was looked up already (the link form
  /// does, in place, under its field): Join shows at once.
  final LinkAnswer? answer;
  final void Function(LinkFailure? failure) back;
  final ValueChanged<OrgIdentity> joined;
  final VoidCallback close;
  final Future<LinkAnswer> Function(Uri link) lookUp;
  final Future<Enrollment> Function(OrgIdentities identities) enrollment;

  @override
  State<PhoneOrgJoin> createState() => _PhoneOrgJoinState();
}

class _PhoneOrgJoinState extends State<PhoneOrgJoin> {
  var _stage = _Stage.lookingUp;
  LinkAnswer? _answer;
  String? _hint;
  JoinProblem? _problem;

  /// Counts the steps begun: one left, or begun again, has its answer
  /// dropped.
  var _attempt = 0;

  @override
  void initState() {
    super.initState();
    if (widget.answer case final answer?) {
      _answer = answer;
      _stage = _Stage.join;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _attempt == 0) _take(answer);
      });
    } else {
      unawaited(_lookUp());
    }
  }

  @override
  void dispose() {
    if (_stage == _Stage.signingIn) unawaited(cancelGoogleSignIn());
    _attempt++;
    super.dispose();
  }

  Future<void> _lookUp() async {
    final attempt = ++_attempt;
    final LinkAnswer answer;
    try {
      answer = await widget.lookUp(widget.link);
    } on LinkFailure catch (failure) {
      if (mounted && attempt == _attempt) widget.back(failure);
      return;
    }
    if (!mounted || attempt != _attempt) return;
    _take(answer);
  }

  /// Join for [answer], or, already joined on this phone, its Claktories
  /// or its waiting page.
  void _take(LinkAnswer answer) {
    final orgs = AppScope.scope(context).connections.orgs;
    if (orgs.of(answer.org) case final kept?) {
      orgs.open(kept);
      widget.joined(kept);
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
    unawaited(Haptics.light());
    setState(() {
      _stage = _Stage.signingIn;
      _problem = null;
    });
    final orgs = AppScope.scope(context).connections.orgs;
    final enrollment = await widget.enrollment(orgs);
    final Joined joined;
    try {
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
      // Closing Google's sheet isn't a problem: back to Join, nothing said.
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
    }
    if (!current()) return;
    switch (joined) {
      case Admitted(:final identity) || Waiting(:final identity):
        unawaited(Haptics.success());
        orgs.open(identity);
        widget.joined(identity);
      case Refused(:final code, :final email):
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

  void _show(JoinProblem problem) {
    unawaited(Haptics.warning());
    setState(() {
      _problem = problem;
      _stage = _Stage.problem;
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
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final answer = _answer;
    final problem = _problem;
    if (_stage == _Stage.lookingUp || answer == null) {
      return _Frame(
        key: const ValueKey('org-join-looking-up'),
        top: Semantics(
          liveRegion: true,
          child: Text(
            breakingAtDots('Looking up ${widget.link.host}…'),
            textAlign: TextAlign.center,
            style: type.body.copyWith(color: palette.textMuted),
          ),
        ),
      );
    }
    final name = answer.shownName;
    if (_stage == _Stage.problem && problem != null) {
      return _Frame(
        key: const ValueKey('org-join-problem'),
        top: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Semantics(
              header: true,
              child: Text(
                breakingAtDots(problem.title),
                style: type.title.copyWith(color: palette.text),
              ),
            ),
            // The name never shows alone: where the link vouches it is.
            const SizedBox(height: Space.xs),
            Text(
              breakingAtDots(answer.shownDomain),
              style: type.caption.copyWith(color: palette.textMuted),
            ),
            const SizedBox(height: Space.s),
            Text(
              problem.body,
              style: type.body.copyWith(color: palette.textMuted),
            ),
          ],
        ),
        foot: Button(
          label: problem.primary,
          primary: true,
          onPressed: () => _act(problem.action),
        ),
      );
    }
    final busy = _stage != _Stage.join;
    return _Frame(
      key: const ValueKey('org-join'),
      top: Column(
        children: [
          _OrgMark(name: name),
          const SizedBox(height: Space.l),
          Semantics(
            header: true,
            child: Text(
              breakingAtDots('Join $name'),
              textAlign: TextAlign.center,
              style: type.title.copyWith(color: palette.text),
            ),
          ),
          const SizedBox(height: Space.xs),
          Text(
            breakingAtDots(answer.shownDomain),
            textAlign: TextAlign.center,
            style: type.body.copyWith(color: palette.textMuted),
          ),
          const SizedBox(height: Space.m),
          // Which Google account: by its domain only where the link
          // vouches for it, bold ([joinBody]).
          Text.rich(
            _strong(joinBody(answer)),
            textAlign: TextAlign.center,
            style: type.body.copyWith(color: palette.text),
          ),
          if (_stage == _Stage.enrolling) ...[
            const SizedBox(height: Space.l),
            Semantics(
              liveRegion: true,
              child: Text(
                'Joining $name…',
                textAlign: TextAlign.center,
                style: type.body.copyWith(color: palette.textMuted),
              ),
            ),
          ],
        ],
      ),
      // Google's words on its button stop growing at twice their size, so
      // the largest text leaves the screen to what Join says.
      foot: MediaQuery.withClampedTextScaling(
        maxScaleFactor: 2,
        child: GoogleSignInButton(
          wide: true,
          onPressed: busy ? null : () => unawaited(_signIn()),
        ),
      ),
    );
  }
}

/// A Join screen's parts: what it says, scrolling when the text is large,
/// over its one action pinned at the foot, under the thumb.
class _Frame extends StatelessWidget {
  const _Frame({super.key, required this.top, this.foot});

  final Widget top;
  final Widget? foot;

  @override
  Widget build(BuildContext context) {
    final foot = this.foot;
    final footed = foot == null
        ? null
        : Padding(
            padding: const EdgeInsets.fromLTRB(
              Space.l,
              Space.s,
              Space.l,
              Space.l,
            ),
            child: foot,
          );
    // A window wider than a phone (an iPad's, before it has a Claktory):
    // a column a dialog's width in its middle, its action under its words.
    if (!isPhoneLayout(context)) {
      return Center(
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 460),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Flexible(
                child: SingleChildScrollView(
                  padding: const EdgeInsets.fromLTRB(
                    Space.l,
                    Space.xl,
                    Space.l,
                    Space.m,
                  ),
                  child: top,
                ),
              ),
              ?footed,
            ],
          ),
        ),
      );
    }
    return ScrollAboveFoot(
      padding: const EdgeInsets.symmetric(
        horizontal: Space.l,
        vertical: Space.xl,
      ),
      center: true,
      top: top,
      foot: footed ?? const SizedBox.shrink(),
    );
  }
}

/// The organization's initial on a tile: it has no picture of its own yet.
class _OrgMark extends StatelessWidget {
  const _OrgMark({required this.name});

  final String name;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final initial = name.isEmpty ? '?' : name.characters.first.toUpperCase();
    return ExcludeSemantics(
      child: SizedBox.square(
        dimension: 64,
        child: DecoratedBox(
          decoration: BoxDecoration(
            color: palette.signal,
            borderRadius: BorderRadius.circular(Radii.panel),
          ),
          child: Center(
            child: MediaQuery.withNoTextScaling(
              child: Text(
                initial,
                style: TypeScale.of(context).title
                    .copyWith(color: const Color(0xFFFFFFFF), fontSize: 30),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// [body]'s words, its strong part bold.
TextSpan _strong(({String text, String? strong}) body) {
  final strong = body.strong;
  final at = strong == null ? -1 : body.text.indexOf(strong);
  if (strong == null || at < 0) return TextSpan(text: body.text);
  return TextSpan(
    children: [
      TextSpan(text: body.text.substring(0, at)),
      TextSpan(
        text: strong,
        style: const TextStyle(fontWeight: FontWeight.w600),
      ),
      TextSpan(text: body.text.substring(at + strong.length)),
    ],
  );
}
