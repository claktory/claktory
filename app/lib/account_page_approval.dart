// Something done on the account page (claktory.com/account, the account
// service's API.md, "The account page's Delete account and Remove"): with
// web approval on, deleting the account or removing a Claktory or a device
// there waits for one of the account's devices to allow it. The Claktory
// this device shows only rings the bell
// (ClaktoryAccount.page_approvals_waiting: each request's id and action);
// it never carries the request or the answer. Needs you lists one item per
// id, and its card fetches the request itself, signed by this device's
// account key (GET /v1/devices/authorizations, kind "web").
//
// The card leads with what the action does, in Claktory's words, then where
// it was asked (the browser's place, network and address, and when), and
// what allowing does. Its yes is named as the action ("Delete account",
// "Remove Studio"), in danger; Don't allow is the default. Allowed only
// from the person's tap in the app, never a notification, a URL, launch
// arguments or a key: the device's owner authenticates first
// (device_approval.dart's confirmOwner), then this Claktory vouches for
// this device (ProveAllowedDevice), and the decision goes signed with the
// fingerprint the card showed. An action this version doesn't know gets
// only Don't allow.
import 'dart:async';

import 'package:flutter/widgets.dart';

import 'account.dart' show showEmailSignIn;
import 'backend.dart';
import 'card_answer.dart' show CardAnswer, PublishesAnswer;
import 'controls.dart';
import 'decision.dart' show CardRow;
import 'device_account.dart'
    show
        AccountServiceError,
        AccountServiceUnreachable,
        DeviceAccount,
        defaultAccountService;
import 'device_approval.dart';
import 'devices.dart' show thisDeviceKind;
import 'identity.dart';
import 'message_time.dart' show clockTime;
import 'mobile/metrics.dart' show TypeScale;
import 'move_approval.dart' show fingerprintGroups;
import 'people/people_view.dart' show peopleAvailable, showPeople;
import 'protocol/factory/v1/factory.pb.dart';
import 'scope.dart';
import 'settings_view.dart' show thisDeviceTitle;
import 'visible_codes.dart' show nameInText, visibleCodes;
import 'your_claktories.dart' show accountServiceName, claktoryAccountService;

/// How long a request waits for the person, from its start (API.md: "for
/// 10 minutes").
const pageRequestLifetime = 600;

/// What the account page asks to do.
enum PageAction {
  deleteAccount('delete_account'),
  removeClaktory('remove_claktory'),
  removeDevice('remove_device');

  const PageAction(this.wire);

  /// As the account service names it.
  final String wire;

  /// The action [wire] names; null for one this version doesn't know.
  static PageAction? of(String wire) =>
      values.where((action) => action.wire == wire).firstOrNull;
}

/// What a request asks, before its card has fetched it (the bell carries
/// only its action): the Needs you row's title, which names nothing the
/// service chose.
String pageRequestTitle(String action) => switch (PageAction.of(action)) {
  PageAction.deleteAccount => 'Delete your Claktory account?',
  PageAction.removeClaktory => 'Remove a Claktory from your account?',
  PageAction.removeDevice => 'Remove a device from your account?',
  null => 'Something on claktory.com/account waits for your approval.',
};

/// A request from the account page, as this device last fetched it.
class PageRequest {
  PageRequest({
    required this.id,
    this.state = 'waiting',
    required this.expiresIn,
    this.action = '',
    this.name = '',
    this.ip = '',
    this.network = '',
    this.place = '',
    this.fingerprint = '',
    this.mayApprove = false,
    this.answeredBy = '',
    DateTime? fetched,
  }) : fetched = fetched ?? DateTime.now();

  factory PageRequest.fromJson(Map<String, Object?> json, {DateTime? fetched}) {
    String text(Object? from, String key) => switch (from) {
      final Map<String, Object?> map when map[key] is String =>
        map[key]! as String,
      _ => '',
    };
    return PageRequest(
      id: text(json, 'id'),
      state: text(json, 'state'),
      expiresIn: switch (json['expires_in']) {
        final int value => value,
        _ => 0,
      },
      action: text(json, 'action'),
      name: text(json['says'], 'name'),
      ip: text(json['seen'], 'ip'),
      network: text(json['seen'], 'network'),
      place: text(json['seen'], 'place'),
      fingerprint: text(json, 'fingerprint'),
      mayApprove: json['may_approve'] == true,
      answeredBy: text(json, 'answered_by'),
      fetched: fetched,
    );
  }

  final String id;

  /// "waiting", or "approved" or "declined" once one of the account's
  /// devices answered it.
  final String state;

  /// Seconds it still waited when fetched.
  final int expiresIn;

  /// As the service names it: delete_account, remove_claktory,
  /// remove_device, or one this version doesn't know.
  final String action;

  /// The Claktory's or device's name, cleaned by the service; "" for the
  /// account.
  final String name;

  /// Where the browser that asked was: its address, network's owner and
  /// place ("" when unknown).
  final String ip;
  final String network;
  final String place;

  /// This request's own code, sent back with the decision: a request that
  /// changed is refused. Blank once it isn't waiting.
  final String fingerprint;

  /// Whether this device signed in to the account by email itself, as an
  /// approver must.
  final bool mayApprove;

  /// The device that answered it; "" when none did, or it's gone.
  final String answeredBy;

  /// When this device fetched it.
  final DateTime fetched;

  PageAction? get known => PageAction.of(action);

  bool get waiting => state == 'waiting';

  /// How one of the account's devices answered it; null while it isn't.
  String? get answered {
    final on = answeredBy.trim().isEmpty
        ? 'another device'
        : visibleCodes(answeredBy.replaceAll(RegExp(r'\s+'), ' '));
    return switch (state) {
      'approved' => 'Allowed on $on',
      'declined' => 'Not allowed on $on. Nothing changed.',
      _ => null,
    };
  }

  /// When it was asked, on this device's clock.
  DateTime get asked =>
      fetched.subtract(Duration(seconds: pageRequestLifetime - expiresIn));

  /// Seconds left at [now].
  int left(DateTime now) => expiresIn - now.difference(fetched).inSeconds;

  /// What it removes, for a sentence: its name isolated so it can't turn
  /// the sentence around.
  String get named => name.trim().isEmpty
      ? (known == PageAction.removeDevice ? 'This device' : 'This Claktory')
      : nameInText(name);

  /// The card's heading, with the name the service gave.
  String get heading => switch (known) {
    PageAction.deleteAccount => 'Delete your Claktory account?',
    PageAction.removeClaktory || PageAction.removeDevice =>
      name.trim().isEmpty
          ? pageRequestTitle(action)
          : 'Remove ${nameInText(name)} from your account?',
    null => pageRequestTitle(action),
  };

  /// Where it was asked: "Asked on claktory.com/account from Rome, Italy ·
  /// Fastweb", leaving out what the service doesn't know; [page] the
  /// account page of a service other than claktory.com.
  String where({String page = 'claktory.com/account'}) {
    final from = [
      if (place.trim().isNotEmpty) _shown(place),
      if (network.trim().isNotEmpty) _shown(network),
    ].join(' · ');
    return from.isEmpty ? 'Asked on $page' : 'Asked on $page from $from';
  }

  /// What allowing it does, in one line.
  String get does => switch (known) {
    PageAction.deleteAccount =>
      'Your account and everything linked to it are deleted right away. '
          "This can't be undone.",
    PageAction.removeClaktory || PageAction.removeDevice =>
      '$named is removed from your account right away.',
    null => '',
  };

  /// The yes, named as the action; null for an action this version doesn't
  /// know.
  String? get allow => switch (known) {
    PageAction.deleteAccount => 'Delete account',
    PageAction.removeClaktory || PageAction.removeDevice =>
      name.trim().isEmpty ? 'Remove' : 'Remove ${nameInText(name)}',
    null => null,
  };

  /// How it reads once allowed here.
  String get allowed => switch (known) {
    PageAction.deleteAccount => 'Your account is being deleted.',
    _ => '$named was removed from your account.',
  };

  /// The owner-authentication prompt's words: the action, never a name the
  /// service passed on. In lower case (device_approval.dart's prompt
  /// capitalises it where it needs to).
  String get ownerReason => switch (known) {
    PageAction.deleteAccount => 'approve deleting your Claktory account',
    PageAction.removeClaktory =>
      'approve removing a Claktory from your account',
    _ => 'approve removing a device from your account',
  };
}

String _shown(String text) => text.trim().isEmpty
    ? 'Unknown'
    : visibleCodes(text.replaceAll(RegExp(r'\s+'), ' '));

/// What it reads once nobody answered in time.
const pageExpiredWords = 'Expired before anyone allowed it. Nothing changed.';

/// What it reads once this device said no.
const pageDeclinedWords = 'Not allowed. Nothing changed.';

/// How long [request] still waits: "9 min left", "Less than a minute
/// left"; empty once it's over.
String pageTimeLeft(PageRequest request, DateTime now) {
  final left = request.left(now);
  if (left <= 0) return '';
  if (left < 60) return 'Less than a minute left';
  return '${left ~/ 60} min left';
}

/// This device's calls about the account page's requests.
abstract interface class PageApprovals {
  /// Whether this device is signed in to the account, so it can look.
  bool get signedIn;

  /// What tells when [signedIn] or [email] changes.
  Listenable get changes;

  /// The email it's signed in with.
  String get email;

  /// The account page's requests waiting, and those answered lately.
  Future<List<PageRequest>> requests();

  /// The person's decision on [id] (`POST /v1/devices/authorizations/<id>`).
  Future<void> decide(String id, Map<String, Object?> decision);
}

/// [PageApprovals] through this device's own sign-in to the account.
class DevicePageApprovals implements PageApprovals {
  const DevicePageApprovals(this.account);

  final DeviceAccount account;

  @override
  bool get signedIn => account.signedIn;

  @override
  Listenable get changes => account;

  @override
  String get email => account.email;

  @override
  Future<List<PageRequest>> requests() async {
    final answer = await account.signed('GET', '/v1/devices/authorizations');
    final now = DateTime.now();
    return [
      for (final request in answer['authorizations'] as List? ?? const [])
        // Never a computer joining: that's its own card.
        if (request is Map<String, Object?> && request['kind'] == 'web')
          PageRequest.fromJson(request, fetched: now),
    ];
  }

  @override
  Future<void> decide(String id, Map<String, Object?> decision) =>
      account.signed('POST', '/v1/devices/authorizations/$id', decision);
}

/// This device's own calls about the account page's requests.
PageApprovals pageApprovalsOf(BuildContext context) =>
    DevicePageApprovals(AppScope.scope(context).connections.account);

/// The requests answered or set aside on this device while the app runs:
/// Needs you lists them no longer, though the bell may still ring until the
/// Claktory hears.
final _settled = <String>{};

/// Forgets what was answered here, for tests.
@visibleForTesting
void forgetSettledPageRequests() => _settled.clear();

/// The account page's requests waiting for [workspace]'s account, as its
/// Claktory last heard, less those answered here.
List<AccountPageApproval> pageRequestsWaiting(Workspace workspace) => [
  for (final request in workspace.account.pageApprovalsWaiting)
    if (request.id.isNotEmpty && !_settled.contains(request.id)) request,
];

/// [backend]'s account page requests, watched through this device's
/// sign-in: what a list of Needs you calls as it builds.
PageRequestWatch watchPageRequests(BuildContext context, Backend backend) =>
    PageRequestWatch.of(backend)..watchWith(pageApprovalsOf(context));

/// What this device knows of the account page's requests to one Claktory's
/// account while the app runs: each as last fetched, and how those
/// answered here ended. Fetches when the bell rings for one it hasn't
/// seen, and ticks while one waits, so its time left counts down.
class PageRequestWatch extends ChangeNotifier {
  PageRequestWatch._(this._backend) {
    _backend.workspace.addListener(_rang);
  }

  static final _watches = Expando<PageRequestWatch>('PageRequestWatch');

  /// [backend]'s, one per Claktory.
  static PageRequestWatch of(Backend backend) =>
      _watches[backend] ??= PageRequestWatch._(backend);

  final Backend _backend;
  PageApprovals? _approvals;
  Timer? _tick;
  var _looking = false;

  final _requests = <String, PageRequest>{};
  final _outcomes = <String, String>{};

  /// [id] as last fetched; null before it was.
  PageRequest? request(String id) => _requests[id];

  /// How [id] ended, answered here; null otherwise.
  String? outcome(String id) => _outcomes[id];

  /// What it looks through, once set.
  PageApprovals? get approvals => _approvals;

  /// Looks through [approvals] (this device's sign-in, or a test's), the
  /// first set, fetching at once when a request rang that it hasn't seen.
  void watchWith(PageApprovals approvals) {
    if (_approvals != null) return;
    _approvals = approvals;
    _rang();
  }

  var _rung = const <String>{};

  Iterable<String> get _waitingIds =>
      pageRequestsWaiting(_backend.workspace.workspace).map((r) => r.id);

  void _rang() {
    final rung = _waitingIds.toSet();
    if (rung.any((id) => !_requests.containsKey(id)) ||
        _rung.difference(rung).any((id) => _outcomes[id] == null)) {
      unawaited(look());
    }
    _rung = rung;
    _ticking();
  }

  /// Fetches the account page's requests again.
  Future<void> look() async {
    final approvals = _approvals;
    if (approvals == null || !approvals.signedIn || _looking) return;
    _looking = true;
    try {
      for (final request in await approvals.requests()) {
        _requests[request.id] = request;
      }
      _ticking();
      notifyListeners();
    } on Object {
      // Said when the person acts; fetched again when the card opens.
    } finally {
      _looking = false;
    }
  }

  /// Every 10 seconds while one rang that still has time, or isn't fetched
  /// yet, and something shows it.
  void _ticking() {
    final now = DateTime.now();
    final counting =
        hasListeners &&
        _waitingIds.any((id) {
          final request = _requests[id];
          return request == null || request.left(now) > 0;
        });
    if (counting && _tick == null) {
      _tick = Timer.periodic(const Duration(seconds: 10), (_) {
        if (_waitingIds.any(
          (id) => _outcomes[id] == null && (_requests[id]?.waiting ?? true),
        )) {
          unawaited(look());
        }
        notifyListeners();
        _ticking();
      });
    } else if (!counting) {
      _tick?.cancel();
      _tick = null;
    }
  }

  /// [id] was answered here, or set aside: Needs you lists it no longer,
  /// and an open card says [outcome].
  void settle(String id, String outcome) {
    _settled.add(id);
    _outcomes[id] = outcome;
    _ticking();
    notifyListeners();
  }

  @override
  void addListener(VoidCallback listener) {
    super.addListener(listener);
    _ticking();
  }

  @override
  void removeListener(VoidCallback listener) {
    super.removeListener(listener);
    _ticking();
  }

  @override
  void dispose() {
    _tick?.cancel();
    _backend.workspace.removeListener(_rang);
    super.dispose();
  }
}

/// Whether the bell still rings for request [id] at [backend].
bool _ringing(Backend backend, String id) =>
    pageRequestsWaiting(backend.workspace.workspace).any((r) => r.id == id);

/// What request [id] asks, as its row and its card's head say it: the
/// action the bell carried, or once it stopped ringing, the one fetched.
String pageRequestHead(Backend backend, String id) {
  final rung = backend.workspace.workspace.account.pageApprovalsWaiting
      .where((request) => request.id == id)
      .firstOrNull;
  return pageRequestTitle(
    rung?.action ?? PageRequestWatch.of(backend).request(id)?.action ?? '',
  );
}

/// How request [id] ended, once it no longer waits here: as answered here,
/// as the account says it was answered elsewhere, expired; "No longer
/// waiting" until this device has fetched which.
String pageRequestEnded(Backend backend, String id) {
  final watch = PageRequestWatch.of(backend);
  final request = watch.request(id);
  if (watch.outcome(id) case final outcome?) return outcome;
  if (request?.answered case final answered?) return answered;
  if (request != null && request.left(DateTime.now()) <= 0) {
    return pageExpiredWords;
  }
  return pageNoLongerWaiting;
}

/// What a request that stopped waiting reads before this device knows how
/// it ended.
const pageNoLongerWaiting = 'No longer waiting';

/// The row's line for request [id]: its time left, or how it ended.
String pageRequestLine(Backend backend, String id) {
  final watch = PageRequestWatch.of(backend);
  final request = watch.request(id);
  if (watch.outcome(id) != null || !_ringing(backend, id)) {
    return pageRequestEnded(backend, id);
  }
  return switch (request) {
    null => 'Waiting for your answer',
    _ when request.answered != null => request.answered!,
    _ => switch (pageTimeLeft(request, DateTime.now())) {
      '' => pageExpiredWords,
      final left => left,
    },
  };
}

/// Request [id]'s card in Needs you: what it does, where it was asked,
/// and Don't allow · the action.
class AccountPageCard extends StatefulWidget {
  const AccountPageCard({
    super.key,
    required this.id,
    this.approvals,
    this.interval = const Duration(seconds: 5),
  });

  final String id;

  /// The service's calls; this device's own sign-in when null.
  final PageApprovals? approvals;

  /// How often it asks the service again while it's open.
  final Duration interval;

  @override
  State<AccountPageCard> createState() => _AccountPageCardState();
}

class _AccountPageCardState extends State<AccountPageCard>
    with PublishesAnswer {
  late final Backend _backend = AppScope.of(context);
  late final PageRequestWatch _watch = PageRequestWatch.of(_backend);
  late final PageApprovals _approvals =
      widget.approvals ?? _watch.approvals ?? pageApprovalsOf(context);
  Timer? _timer;
  var _busy = false;
  String? _error;

  /// Refused because this device isn't one of the account's Messages
  /// devices yet: People adds it, then it allows.
  var _notOnMessages = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_timer == null) {
      _watch.addListener(_changed);
      _backend.workspace.addListener(_changed);
      _backend.cannotApprove.addListener(_changed);
      _approvals.changes.addListener(_changed);
      _watch.watchWith(_approvals);
      unawaited(_watch.look());
      _timer = Timer.periodic(widget.interval, (_) {
        if (!_busy && _unsettled) unawaited(_watch.look());
      });
    }
  }

  @override
  void dispose() {
    _timer?.cancel();
    _watch.removeListener(_changed);
    _backend.workspace.removeListener(_changed);
    _backend.cannotApprove.removeListener(_changed);
    _approvals.changes.removeListener(_changed);
    super.dispose();
  }

  void _changed() {
    if (mounted) setState(() {});
  }

  /// The account page it was asked on: claktory.com's, or the one of the
  /// service this Claktory's account is at.
  String get _page => switch (claktoryAccountService(_backend)) {
    final service? when service != defaultAccountService =>
      '${accountServiceName(service)}/account',
    _ => 'claktory.com/account',
  };

  /// Whether the bell still rings for it and it wasn't answered here.
  bool get _waiting =>
      pageRequestsWaiting(_backend.workspace.workspace)
          .any((request) => request.id == widget.id);

  PageRequest? get _request => _watch.request(widget.id);

  bool get _unsettled =>
      _watch.outcome(widget.id) == null &&
      (_waiting || (_request?.waiting ?? true));

  /// Whether the action can be allowed now.
  bool get _canAllow {
    final request = _request;
    return request != null &&
        request.known != null &&
        _waiting &&
        request.waiting &&
        request.mayApprove &&
        request.fingerprint.isNotEmpty &&
        _backend.cannotApprove.value.isEmpty &&
        request.left(DateTime.now()) > 0;
  }

  /// Why this device can't allow it, said in place of the action; null
  /// when it can.
  String? _whyNot(PageRequest request) {
    if (request.known == null) {
      return "This version of Claktory can't show what it asks, so it can "
          "only say Don't allow. Update Claktory to see it.";
    }
    if (!request.mayApprove) {
      return 'To allow it on this $thisDeviceKind, sign in with your email '
          'first.';
    }
    final cannot = _backend.cannotApprove.value;
    return cannot.isEmpty ? null : cannot;
  }

  /// How it ended, once it did; null while it waits.
  String? get _ended {
    final ended = pageRequestEnded(_backend, widget.id);
    if (ended != pageNoLongerWaiting || !_waiting) return ended;
    return null;
  }

  Future<void> _allow() async {
    final request = _request;
    if (request == null || !_canAllow || _busy) return;
    setState(() {
      _busy = true;
      _error = null;
      _notOnMessages = false;
    });
    try {
      // The person, deliberately, on this device: nothing goes before.
      await deviceApprover.confirmOwner(reason: request.ownerReason);
      if (request.left(DateTime.now()) <= 0) {
        _watch.settle(request.id, pageExpiredWords);
        return;
      }
      // This Claktory vouches for this device, for this request only.
      final allowed = await _backend.proveAllowedDevice(request.id);
      await _approvals.decide(request.id, {
        'approve': true,
        'fingerprint': request.fingerprint,
        'allowed': allowed,
      });
      _watch.settle(request.id, request.allowed);
    } on OwnerNotAuthenticated catch (refused) {
      _say(switch (refused.reason) {
        OwnerAuthFailure.cancelled => null,
        OwnerAuthFailure.failed =>
          "This device couldn't confirm it's you, so nothing was allowed.",
        OwnerAuthFailure.unavailable =>
          'To allow it here, set up $ownerLockToSetUp on this device first.',
      });
    } on UnimplementedError {
      _say("This device can't allow it yet.");
    } on RequestFailure catch (failure) {
      _say(failure.message);
    } on AccountServiceError catch (error) {
      _refused(error);
    } on AccountServiceUnreachable {
      _say(
        "Can't reach your account right now, so nothing was decided. Try "
        'again.',
      );
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _decline() async {
    final request = _request;
    if (request == null || _busy) return;
    setState(() {
      _busy = true;
      _error = null;
      _notOnMessages = false;
    });
    try {
      await _approvals.decide(request.id, {
        'approve': false,
        'fingerprint': request.fingerprint,
      });
      _watch.settle(request.id, pageDeclinedWords);
    } on AccountServiceError catch (error) {
      _refused(error);
    } on AccountServiceUnreachable {
      _say(
        "Can't reach your account right now, so nothing was decided. Try "
        'again.',
      );
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _signInByEmail() async {
    await showEmailSignIn(context);
    await _watch.look();
  }

  /// Sets it aside here once it ended by itself.
  void _ok() => _watch.settle(widget.id, _ended ?? pageExpiredWords);

  void _refused(AccountServiceError error) {
    switch (error.code) {
      case 'expired_token' || 'not_found':
        _watch.settle(widget.id, pageExpiredWords);
      case 'fingerprint_changed':
        // Not what the card showed: shown again as it is now.
        _say(
          'What it asks changed after this was shown, so nothing was '
          'decided. Look at the card again.',
        );
        unawaited(_watch.look());
      default:
        _notOnMessages = error.code == 'not_on_messages_devices';
        _say(switch (error.code) {
          'not_on_messages_devices' =>
            'First add this $thisDeviceKind to Your devices in People: on a '
                'device already there, choose Add a device… in People. Then '
                'allow this again.',
          'not_allowed_to_approve' =>
            "This device can't allow it. Allow it on a device you signed in "
                "to with your email that's connected to one of your "
                'Claktories.',
          'unavailable' =>
            "Couldn't check your devices just now, so nothing was decided. "
                'Try again.',
          _ =>
            error.message.isEmpty
                ? "Couldn't send your answer."
                : error.message,
        });
    }
  }

  void _say(String? words) {
    if (mounted) setState(() => _error = words);
  }

  // Only Don't allow is bound to the keys: the action is the person's tap
  // on its own button, never a key.
  @override
  CardAnswer answerNow() {
    final key = 'accountPage:${widget.id}';
    if (_ended != null) {
      return CardAnswer(
        key: key,
        docked: false,
        yes: _watch.outcome(widget.id) == null ? 'OK' : '',
        no: '',
        onYes: _watch.outcome(widget.id) == null ? () async => _ok() : null,
      );
    }
    return CardAnswer(
      key: key,
      docked: false,
      yes: '',
      no: "Don't allow",
      busy: _busy,
      error: _error,
      onNo: _request == null || _busy ? null : (_) => _decline(),
    );
  }

  @override
  Widget build(BuildContext context) {
    publishAnswer();
    final palette = Palette.of(context);
    final type = TypeScale.of(context);
    final muted = type.caption.copyWith(color: palette.textMuted);
    final account = _backend.workspace.workspace.account;
    final ended = _ended;
    // How it ended comes first: allowing Delete account signs this device
    // out with the account, and the card still says what it did.
    if (ended != null) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            ended,
            key: const ValueKey('page-outcome'),
            style: type.body.copyWith(color: palette.text),
          ),
          if (_watch.outcome(widget.id) == null) ...[
            const SizedBox(height: Space.m),
            CardRow(
              primary: Button(label: 'OK', primary: true, onPressed: _ok),
            ),
          ],
        ],
      );
    }
    if (!_approvals.signedIn) {
      return Text(
        'To answer it, sign in on this device, in Settings → '
        '$thisDeviceTitle.',
        style: muted,
      );
    }
    if (account.email.isNotEmpty &&
        _approvals.email.toLowerCase() != account.email.toLowerCase()) {
      return Text(
        'This device is signed in to ${nameInText(_approvals.email)}, not '
        '${nameInText(account.email)}. Answer it on a device signed in to '
        '${nameInText(account.email)}.',
        style: muted,
      );
    }
    final request = _request;
    if (request == null) {
      return Text(
        _error ?? 'Getting the request from your account…',
        style: _error == null
            ? muted
            : type.caption.copyWith(color: palette.danger),
      );
    }
    final now = DateTime.now();
    Widget fact(String label, String value, {String? key}) => Padding(
      padding: const EdgeInsets.only(top: Space.xs),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(width: 120, child: Text(label, style: muted)),
          Expanded(
            child: Text(
              value,
              key: key == null ? null : ValueKey(key),
              style: type.body.copyWith(color: palette.text),
            ),
          ),
        ],
      ),
    );
    final whyNot = _whyNot(request);
    final allow = request.allow;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          request.heading,
          key: const ValueKey('page-heading'),
          style: type.body.copyWith(
            color: palette.text,
            fontWeight: FontWeight.w600,
          ),
        ),
        const SizedBox(height: Space.xs),
        Text(request.where(page: _page), style: muted),
        const SizedBox(height: Space.s),
        if (request.ip.isNotEmpty) fact('Address', _shown(request.ip)),
        fact(
          'Asked',
          '${clockTime(request.asked.millisecondsSinceEpoch, h24: MediaQuery.maybeAlwaysUse24HourFormatOf(context) ?? true)}'
              ' · ${pageTimeLeft(request, now)}',
          key: 'page-asked',
        ),
        if (request.fingerprint.isNotEmpty) ...[
          const SizedBox(height: Space.s),
          Text(
            'For support: ${fingerprintGroups(request.fingerprint)}',
            style: type.caption.copyWith(color: palette.textFaint),
          ),
        ],
        const SizedBox(height: Space.m),
        if (request.does.isNotEmpty)
          Text(request.does, style: type.body.copyWith(color: palette.text)),
        Text("If you didn't ask for this, choose Don't allow.", style: muted),
        if (whyNot != null) ...[
          const SizedBox(height: Space.s),
          Text(whyNot, key: const ValueKey('page-why-not'), style: muted),
        ],
        const SizedBox(height: Space.m),
        // Don't allow is the filled default; the action, in danger, beside
        // it only when this device may allow it.
        CardRow(
          line: switch (_error) {
            final error? => Text(
              error,
              style: type.caption.copyWith(color: palette.danger),
            ),
            null => null,
          },
          quiet: [
            if (_notOnMessages && peopleAvailable(_backend.workspace.workspace))
              Button(
                label: 'Open People',
                onPressed: () => showPeople(context),
              ),
            if (request.known != null && !request.mayApprove)
              Button(
                label: 'Sign in with email…',
                onPressed: _busy || !_waiting ? null : _signInByEmail,
              )
            else if (allow != null && whyNot == null)
              Button(
                label: _busy ? 'Working…' : allow,
                danger: true,
                onPressed: _canAllow && !_busy ? _allow : null,
              ),
          ],
          primary: Button(
            label: "Don't allow",
            primary: true,
            onPressed: _busy || !_waiting ? null : _decline,
          ),
        ),
      ],
    );
  }
}
