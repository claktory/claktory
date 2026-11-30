import 'dart:async';

import 'package:flutter/widgets.dart';

import '../connections.dart';
import '../controls.dart';
import '../identity.dart';
import '../org/enroll.dart' show Enrollment;
import '../org/identities.dart' show OrgIdentities;
import '../org/identity.dart' show OrgIdentity, OrgState;
import '../org/join_view.dart' show OrgInPage, OrgWaitingPage, orgHasNothing;
import '../org/join_words.dart' show breakingAtDots;
import '../rail.dart' show claktoryInitials;
import '../scope.dart';
import '../devices.dart' show thisDeviceKind;
import 'header.dart';
import 'metrics.dart';
import 'platform_policy.dart';
import 'presentation.dart' show presentSheet;

/// The organization a phone with nothing else opens on, as its root: its
/// only place, while every organization it joined keeps it waiting or
/// gives it nothing to open. Null once there's anything else (a
/// Claktory of its own, or one an organization gives).
OrgIdentity? phoneOrgOnly(Connections connections) {
  if (connections.saved.isNotEmpty || connections.orgPlaces.isNotEmpty) {
    return null;
  }
  final orgs = connections.orgs;
  final all = orgs.all;
  if (all.isEmpty || !all.every((identity) => orgHasNothing(orgs, identity))) {
    return null;
  }
  return all.first;
}

/// [identity]'s organization as the phone's first page, while it's this
/// phone's only place ([phoneOrgOnly]): Menu and its name along the top,
/// then its waiting page, or You're in until it gives a Claktory. No Back:
/// it's where the app starts, so Back leaves the app. Menu lists it and
/// Add a Claktory ([onAdd]).
class PhoneOrgHome extends StatelessWidget {
  const PhoneOrgHome({
    super.key,
    required this.identity,
    required this.enrollment,
    required this.onAdd,
  });

  final OrgIdentity identity;
  final Future<Enrollment> Function(OrgIdentities identities) enrollment;
  final VoidCallback onAdd;

  @override
  Widget build(BuildContext context) {
    final orgs = AppScope.scope(context).connections.orgs;
    return ListenableBuilder(
      listenable: orgs,
      builder: (context, _) {
        final live = orgs.of(identity.org) ?? identity;
        final palette = Palette.of(context);
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            PhoneHeader(
              leading: HeaderButton.menu(onTap: () => _menu(context, live)),
              title: Text(
                breakingAtDots(live.answer.shownName),
                style: PhoneType.emphasis.copyWith(color: palette.text),
              ),
              search: false,
            ),
            Expanded(
              child: live.state == OrgState.waiting
                  ? OrgWaitingPage(
                      key: ValueKey('org-waiting:${live.org}'),
                      identity: live,
                      enrollment: enrollment,
                    )
                  : OrgInPage(key: ValueKey(live.org), identity: live),
            ),
          ],
        );
      },
    );
  }

  /// Menu: where this phone can go, the organization first, then Add a
  /// Claktory, as a phone's list of Claktories reads.
  void _menu(BuildContext context, OrgIdentity live) {
    unawaited(
      presentSheet<void>(
        context,
        title: 'Claktories',
        builder: (context, close) => Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            _MenuRow(
              leading: _OrgSquare(live),
              label: breakingAtDots(live.answer.shownName),
              detail: live.state == OrgState.waiting
                  ? 'Waiting for ${live.answer.shownName} to allow this '
                        '$thisDeviceKind'
                  : 'No Claktory yet',
              selected: true,
              onTap: close,
            ),
            _MenuRow(
              leading: const _AddSquare(),
              label: 'Add a Claktory',
              onTap: () {
                close();
                onAdd();
              },
            ),
          ],
        ),
      ),
    );
  }
}

class _MenuRow extends StatelessWidget {
  const _MenuRow({
    required this.leading,
    required this.label,
    this.detail,
    this.selected = false,
    required this.onTap,
  });

  final Widget leading;
  final String label;
  final String? detail;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final detail = this.detail;
    return Semantics(
      button: true,
      selected: selected,
      label: detail == null ? label : '$label, $detail',
      excludeSemantics: true,
      onTap: onTap,
      child: Pressable(
        onTap: onTap,
        builder: (context, hovered) => Container(
          constraints: BoxConstraints(
            minHeight: PhonePlatformPolicy.least(context, Touch.target),
          ),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.s,
            vertical: Space.xs,
          ),
          decoration: BoxDecoration(
            color: hovered ? palette.hover : null,
            borderRadius: BorderRadius.circular(Radii.control),
          ),
          child: Row(
            children: [
              leading,
              const SizedBox(width: Space.m),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      label,
                      style: PhoneType.body.copyWith(color: palette.text),
                    ),
                    if (detail != null)
                      Text(
                        detail,
                        style: PhoneType.caption.copyWith(
                          color: palette.textMuted,
                        ),
                      ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// The organization's initials, faint, on a hairline square: it has
/// nothing to open yet.
class _OrgSquare extends StatelessWidget {
  const _OrgSquare(this.identity);

  final OrgIdentity identity;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Container(
      width: 32,
      height: 32,
      alignment: Alignment.center,
      padding: const EdgeInsets.all(3),
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(Radii.control),
        border: Border.all(color: palette.hairline),
      ),
      child: FittedBox(
        fit: BoxFit.scaleDown,
        child: Text(
          claktoryInitials(identity.answer.shownName),
          maxLines: 1,
          style: PhoneType.caption.copyWith(color: palette.textFaint),
        ),
      ),
    );
  }
}

class _AddSquare extends StatelessWidget {
  const _AddSquare();

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return SizedBox(
      width: 32,
      height: 32,
      child: Center(
        child: ExtensionGlyph(
          icon: 'plus',
          name: 'Add',
          color: palette.textMuted,
        ),
      ),
    );
  }
}
