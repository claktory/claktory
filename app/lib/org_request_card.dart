// The org Claktory's own requests in its admins' Needs you
// (Workspace.org_requests): a device waiting for an admin, one signed in
// with another Google account, the door's notice that it turned someone
// away, and someone who joined with no Claktory yet. Each is answered in
// place (DecideOrgRequest, which goes through the org app's own decision),
// with a quiet way to the org app's tab it belongs to; each goes once it's
// dealt with anywhere, the org app included.
import 'dart:convert';

import 'package:flutter/widgets.dart';

import 'app_dock.dart' show openApp;
import 'backend.dart';
import 'card_answer.dart';
import 'controls.dart';
import 'decision.dart' show CardLine, CardRow;
import 'identity.dart';
import 'mobile/metrics.dart' show TypeScale;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'visible_codes.dart' show nameInText, proseCodes;

/// The organization's name as the person connected sees it, else "the
/// organization".
String orgNameOf(Workspace workspace) {
  final name = workspace.org.orgName.trim();
  return name.isEmpty ? 'the organization' : nameInText(name);
}

/// The org request [id], while it waits.
OrgRequest? orgRequestOf(Workspace workspace, String id) =>
    workspace.orgRequests.where((request) => request.id == id).firstOrNull;

/// The glyph [request] shows by its row: the device asking, else a
/// shield for one that may not be who it says, else people.
String orgRequestGlyph(OrgRequest request) => switch (request.kind) {
  OrgRequestKind.ORG_REQUEST_KIND_DEVICE => switch (request.platform) {
    'ios' || 'android' => 'smartphone',
    'ipados' => 'tablet',
    'macos' || 'linux' => 'laptop-minimal',
    _ => 'monitor',
  },
  OrgRequestKind.ORG_REQUEST_KIND_OTHER_ACCOUNT ||
  OrgRequestKind.ORG_REQUEST_KIND_DOOR_NOTICE => 'shield-alert',
  _ => 'users',
};

/// Whom [request] is about: their name, else their email.
String _person(OrgRequest request) {
  final name = request.personName.trim();
  if (name.isNotEmpty) return nameInText(name);
  return request.email.isEmpty ? 'Someone' : nameInText(request.email);
}

/// "an iPhone", "a Mac", from a device's platform as it enrolled.
String _aDevice(String platform) => switch (platform) {
  'ios' => 'an iPhone',
  'ipados' => 'an iPad',
  'macos' => 'a Mac',
  'windows' => 'a PC',
  'android' => 'an Android device',
  'linux' => 'a Linux computer',
  _ => 'a device',
};

const _ordinals = [
  'first',
  'second',
  'third',
  'fourth',
  'fifth',
  'sixth',
  'seventh',
  'eighth',
  'ninth',
  'tenth',
];

String _ordinal(int n) =>
    n >= 1 && n <= _ordinals.length ? _ordinals[n - 1] : '${n}th';

/// What [request] asks, as its title (and Needs you's line under who asks).
String orgRequestTitle(Workspace workspace, OrgRequest request) {
  final org = orgNameOf(workspace);
  return switch (request.kind) {
    OrgRequestKind.ORG_REQUEST_KIND_DEVICE =>
      '${_person(request)} asks to add ${_aDevice(request.platform)} to '
          '$org',
    OrgRequestKind.ORG_REQUEST_KIND_OTHER_ACCOUNT =>
      'A different Google account signed in as '
          '${nameInText(request.email)}',
    // The notice names no one: it's in its own words.
    OrgRequestKind.ORG_REQUEST_KIND_DOOR_NOTICE => "Someone couldn't join $org",
    OrgRequestKind.ORG_REQUEST_KIND_JOINED => '${_person(request)} joined $org',
    _ => 'A request from $org',
  };
}

/// What [request] says under its title; empty for none.
String orgRequestBody(Workspace workspace, OrgRequest request) {
  final org = orgNameOf(workspace);
  final person = _person(request);
  switch (request.kind) {
    case OrgRequestKind.ORG_REQUEST_KIND_DEVICE:
      if (request.deviceNumber == 0) return '';
      final which =
          "It would be $person's ${_ordinal(request.deviceNumber)} device.";
      return request.perPerson == 0
          ? which
          : '$which ${org[0].toUpperCase()}${org.substring(1)} allows '
                '${request.perPerson} per person.';
    case OrgRequestKind.ORG_REQUEST_KIND_OTHER_ACCOUNT:
      return "It isn't the Google account $person joined with.";
    case OrgRequestKind.ORG_REQUEST_KIND_JOINED:
      return '$person has no Claktory to work in yet.';
    default:
      return '';
  }
}

/// How [request] ended as History says it: "Allowed", "Not allowed",
/// "Dismissed".
String orgRequestOutcome(NeedsYouOutcome outcome) => switch (outcome) {
  NeedsYouOutcome.NEEDS_YOU_OUTCOME_APPROVED => 'Allowed',
  NeedsYouOutcome.NEEDS_YOU_OUTCOME_DENIED => 'Not allowed',
  NeedsYouOutcome.NEEDS_YOU_OUTCOME_DISMISSED => 'Dismissed',
  _ => 'Dealt with',
};

/// The org app's tab [request] belongs to: People, Devices or Claktories.
({String label, String tab}) orgRequestTab(OrgRequest request) =>
    switch (request.kind) {
      OrgRequestKind.ORG_REQUEST_KIND_DOOR_NOTICE => (
        label: 'Open People',
        tab: 'people',
      ),
      OrgRequestKind.ORG_REQUEST_KIND_JOINED => (
        label: 'Open Claktories',
        tab: 'claktories',
      ),
      _ => (label: 'Open Devices', tab: 'devices'),
    };

/// Opens the org app on [tab], if this Claktory has it.
void openOrgTab(BuildContext context, String tab) {
  final app = AppScope.of(context).workspace.workspace.apps
      .where((app) => app.id == 'org')
      .firstOrNull;
  if (app == null) return;
  openApp(context, app, '', jsonEncode({'tab': tab}));
}

/// One of the org Claktory's requests ([request] null once it no longer
/// waits: how it ended here, else that it was dealt with elsewhere).
class OrgRequestCard extends StatefulWidget {
  const OrgRequestCard({super.key, required this.request});

  final OrgRequest? request;

  @override
  State<OrgRequestCard> createState() => _OrgRequestCardState();
}

class _OrgRequestCardState extends State<OrgRequestCard> with PublishesAnswer {
  var _busy = false;
  String? _error;
  String? _ended;

  /// What it answers yes with, and no: the safe answer is the card's
  /// primary, so a different account's has only Don't allow.
  ({String yes, OrgRequestAnswer yesAnswer, String? no})? _answers(
    OrgRequest request,
  ) => switch (request.kind) {
    OrgRequestKind.ORG_REQUEST_KIND_DEVICE => (
      yes: 'Allow',
      yesAnswer: OrgRequestAnswer.ORG_REQUEST_ANSWER_ALLOW,
      no: "Don't allow",
    ),
    OrgRequestKind.ORG_REQUEST_KIND_OTHER_ACCOUNT => (
      yes: "Don't allow",
      yesAnswer: OrgRequestAnswer.ORG_REQUEST_ANSWER_DENY,
      no: null,
    ),
    OrgRequestKind.ORG_REQUEST_KIND_DOOR_NOTICE ||
    OrgRequestKind.ORG_REQUEST_KIND_JOINED => (
      yes: 'Dismiss',
      yesAnswer: OrgRequestAnswer.ORG_REQUEST_ANSWER_DISMISS,
      no: null,
    ),
    _ => null,
  };

  static String _endedAs(OrgRequestAnswer answer) => switch (answer) {
    OrgRequestAnswer.ORG_REQUEST_ANSWER_ALLOW => 'Allowed.',
    OrgRequestAnswer.ORG_REQUEST_ANSWER_DENY => 'Not allowed.',
    _ => 'Dismissed.',
  };

  Future<void> _decide(
    OrgRequest request,
    OrgRequestAnswer answer, {
    bool rethrowing = false,
  }) async {
    setState(() {
      _busy = true;
      _error = null;
    });
    String? error;
    try {
      await AppScope.of(context).decideOrgRequest(request.id, answer);
    } on RequestFailure catch (failure) {
      error = failure.message;
    }
    if (!mounted) return;
    setState(() {
      _busy = false;
      _error = error;
      if (error == null) _ended = _endedAs(answer);
    });
    if (error != null && rethrowing) throw RequestFailure(error);
  }

  @override
  CardAnswer? answerNow() {
    final request = widget.request;
    if (request == null) return null;
    final answers = _answers(request);
    if (answers == null) return null;
    final no = answers.no;
    return CardAnswer(
      key: 'org:${request.id}',
      docked: false,
      rowDocked: bareInDock,
      yes: answers.yes,
      no: no ?? '',
      busy: _busy,
      error: _error,
      onYes: _busy
          ? null
          : () => _decide(request, answers.yesAnswer, rethrowing: true),
      onNo: _busy || no == null
          ? null
          : (_) => _decide(
              request,
              OrgRequestAnswer.ORG_REQUEST_ANSWER_DENY,
              rethrowing: true,
            ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final workspace = AppScope.of(context).workspace.workspace;
    final request = widget.request;
    publishAnswer();
    if (request == null) {
      return Text(
        _error ?? _ended ?? 'It was dealt with elsewhere.',
        style: type.caption.copyWith(
          color: _error == null ? palette.textFaint : palette.danger,
        ),
      );
    }
    final answers = _answers(request);
    final body = orgRequestBody(workspace, request);
    final tab = orgRequestTab(request);
    final hasOrgApp = workspace.apps.any((app) => app.id == 'org');
    final no = answers?.no;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: Space.s,
      children: [
        Text(
          orgRequestTitle(workspace, request),
          style: type.emphasis.copyWith(color: palette.text),
        ),
        if (request.kind == OrgRequestKind.ORG_REQUEST_KIND_DOOR_NOTICE)
          _DoorNotice(org: orgNameOf(workspace), notice: request.notice)
        else if (body.isNotEmpty)
          Text(body, style: type.body.copyWith(color: palette.textMuted)),
        if (answers != null && !bareInDock)
          CardRow(
            line: switch ((_error, _busy)) {
              (final error?, _) => CardLine(error, color: palette.danger),
              (null, true) => const CardLine('Sending…'),
              _ => null,
            },
            quiet: [
              if (hasOrgApp)
                Button(
                  label: tab.label,
                  filled: true,
                  onPressed: () => openOrgTab(context, tab.tab),
                ),
              if (no != null)
                Button(
                  label: no,
                  filled: true,
                  onPressed: _busy
                      ? null
                      : () => _decide(
                          request,
                          OrgRequestAnswer.ORG_REQUEST_ANSWER_DENY,
                        ),
                ),
            ],
            primary: Button(
              label: answers.yes,
              primary: true,
              onPressed: _busy
                  ? null
                  : () => _decide(request, answers.yesAnswer),
            ),
          ),
        if (bareInDock && _error != null)
          Semantics(
            liveRegion: true,
            child: CardLine(_error!, color: palette.danger),
          ),
      ],
    );
  }
}

/// The door's notice, as plain text under a "From Acme" tag: a
/// hosted service's words, which Claktory doesn't vouch for, so never
/// read as Markdown or links.
class _DoorNotice extends StatelessWidget {
  const _DoorNotice({required this.org, required this.notice});

  final String org;
  final String notice;

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final whose = 'From ${org[0].toUpperCase()}${org.substring(1)}';
    return Text.rich(
      TextSpan(
        children: [
          WidgetSpan(
            alignment: PlaceholderAlignment.middle,
            child: Container(
              margin: const EdgeInsetsDirectional.only(end: Space.s),
              padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
              decoration: BoxDecoration(
                color: palette.hover,
                borderRadius: BorderRadius.circular(Radii.control),
              ),
              child: Text(
                whose,
                style: type.caption.copyWith(color: palette.textMuted),
              ),
            ),
          ),
          TextSpan(text: proseCodes(notice)),
        ],
      ),
      style: type.body.copyWith(color: palette.textMuted),
    );
  }
}
