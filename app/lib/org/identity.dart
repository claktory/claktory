// An organization's identity on this device: what joining it left here
// (interface 11 §1). Beside the person's own Claktories, never mixed with
// them, and only four things: the organization's key, its link, this
// device's own key for it and, once in, the organization's pass for that
// key. Where the link points and which Claktories it may open are asked
// again at each start and kept in memory only. Nothing from the Google
// sign-in that got it.
import 'dart:convert';

import 'package:flutter/foundation.dart';

/// What an organization's link answers (interface 06 §B, 11 §2): where its
/// door, relays and Claktory are, and the Google client each platform
/// signs in with.
@immutable
class LinkAnswer {
  const LinkAnswer({
    required this.link,
    this.name = '',
    this.domain = '',
    this.org = '',
    this.enroll = '',
    this.door = '',
    this.relays = const [],
    this.lookup = '',
    this.google = const {},
  });

  /// [json] as the link answered it, opened at [link]; null when it isn't
  /// an organization's answer.
  static LinkAnswer? parse(Uri link, Object? json) {
    if (json is! Map || json['v'] != 1) return null;
    String text(String key) => json[key] is String ? json[key] as String : '';
    final google = json['google'];
    return LinkAnswer(
      link: link,
      name: text('name'),
      domain: text('domain'),
      org: text('org'),
      enroll: text('enroll'),
      door: text('door'),
      relays: [
        for (final relay in json['relays'] is List ? json['relays'] : const [])
          if (relay is String) relay,
      ],
      lookup: text('lookup'),
      google: {
        if (google is Map)
          for (final MapEntry(:key, :value) in google.entries)
            if (key is String && value is String) key: value,
      },
    );
  }

  final Uri link;

  /// "Acme"; empty when it doesn't say.
  final String name;

  /// "acme.com", as the link's answer claims it: shown only through
  /// [shownDomain].
  final String domain;

  /// The organization's key, base64url.
  final String org;

  /// Its Claktory's endpoint, hex: where devices enroll.
  final String enroll;

  /// Its door; empty when it has none (only reachable on its own network).
  final String door;
  final List<String> relays;
  final String lookup;

  /// Google client ids by what a platform presents: `apple`,
  /// `android_web`, `desktop`; and `desktop_secret`, the desktop client's
  /// secret.
  final Map<String, String> google;

  /// What the person reads it as: its name, else the link's host. The name
  /// is only the link's word, so it never shows without [shownDomain].
  String get shownName => name.isNotEmpty ? name : link.host;

  /// Where the organization is, as far as the link vouches for it: its
  /// [domain] when the link's host is that domain or under it (TLS
  /// vouches only for the host), else the host itself.
  String get shownDomain {
    final host = link.host.toLowerCase();
    final claimed = domain.toLowerCase();
    return claimed.isNotEmpty && (host == claimed || host.endsWith('.$claimed'))
        ? claimed
        : host;
  }

  /// Whether a device can join with it: it says which organization and
  /// where it enrolls.
  bool get joinable => org.isNotEmpty && enroll.isNotEmpty;
}

/// What an organization's Claktory is to the person: the organization's
/// own, a chat, or a member's.
enum OrgRole { org, chat, member }

/// One of an organization's Claktories this identity may connect to.
@immutable
class OrgPlace {
  const OrgPlace({
    required this.endpoint,
    required this.name,
    this.role = OrgRole.member,
  });

  /// Its endpoint id, hex.
  final String endpoint;

  /// "Sales".
  final String name;
  final OrgRole role;

  @override
  bool operator ==(Object other) =>
      other is OrgPlace &&
      other.endpoint == endpoint &&
      other.name == name &&
      other.role == role;

  @override
  int get hashCode => Object.hash(endpoint, name, role);
}

/// Where an identity may go, as the organization signed it (06 §C's signed
/// places, checked before it gets here): kept in memory only, asked again
/// at each start.
@immutable
class OrgPlaces {
  const OrgPlaces({
    required this.serial,
    this.iat = 0,
    required this.person,
    required this.places,
  });

  /// The organization's people version it was made at.
  final int serial;

  /// When it was signed, in seconds since 1970.
  final int iat;

  /// The person it's for: their verified email.
  final String person;

  /// The organization's own Claktory first, then the rest as signed.
  final List<OrgPlace> places;

  /// Whether it may replace [last], the one taken before this run: newer
  /// in [iat] or [serial] and older in neither, or the same pair saying
  /// the same places. The same pair saying other places is a replay.
  bool follows(OrgPlaces? last) {
    if (last == null) return true;
    if (iat < last.iat || serial < last.serial) return false;
    if (iat > last.iat || serial > last.serial) return true;
    return listEquals(places, last.places);
  }

  /// [places] with the organization's own first.
  OrgPlaces ordered() => OrgPlaces(
    serial: serial,
    iat: iat,
    person: person,
    places: [
      ...places.where((place) => place.role == OrgRole.org),
      ...places.where((place) => place.role != OrgRole.org),
    ],
  );
}

/// Where joining stands: waiting for an admin to allow this device, or in.
enum OrgState { waiting, admitted }

/// The person [pass] names: their verified email, as the organization
/// signed it. Read only from a pass the link client checked.
String passPerson(String pass) {
  final payload = pass.split('.').first;
  try {
    final json = jsonDecode(
      utf8.decode(base64Url.decode(base64Url.normalize(payload))),
    );
    return json is Map && json['person'] is String
        ? json['person'] as String
        : '';
  } on FormatException {
    return '';
  }
}

/// An organization this device joined, or waits to: its own [deviceKey],
/// and once in, the organization's [pass] for it.
@immutable
class OrgIdentity {
  const OrgIdentity({
    required this.answer,
    required this.deviceKey,
    this.pass = '',
    this.email = '',
  });

  /// What its link answered this run; until it does (offline, or before
  /// it's asked), only the link and the organization's key, so it's named
  /// by the link's host.
  final LinkAnswer answer;

  /// This device's key for this organization alone (hex, as the tunnel
  /// takes it): never the key of any other identity.
  final String deviceKey;

  /// The device pass the organization's Claktory issued, checked before it
  /// was kept; empty while waiting.
  final String pass;

  /// The email it joined with, for showing: the pass's person once in,
  /// else what joining said this run; never kept.
  final String email;

  /// The organization's key: one identity per organization.
  String get org => answer.org;

  /// Its link, as the person gave it.
  Uri get link => answer.link;

  /// Waiting until the organization gives this device a pass.
  OrgState get state => pass.isEmpty ? OrgState.waiting : OrgState.admitted;

  OrgIdentity copyWith({String? pass, String? email, LinkAnswer? answer}) =>
      OrgIdentity(
        answer: answer ?? this.answer,
        deviceKey: deviceKey,
        pass: pass ?? this.pass,
        email: email ?? this.email,
      );

  /// As it's kept: one JSON text of the four things, and nothing else.
  String encode() => jsonEncode({
    'kind': 'org',
    'org': org,
    'link': link.toString(),
    'device_key': deviceKey,
    if (pass.isNotEmpty) 'pass': pass,
  });

  /// What [encode] wrote, or what an older app kept (its other fields
  /// dropped); null when it isn't an identity this app reads.
  static OrgIdentity? decode(String text) {
    final Object? json;
    try {
      json = jsonDecode(text);
    } on FormatException {
      return null;
    }
    if (json is! Map || json['kind'] != 'org') return null;
    // An older app kept the link's whole answer.
    final old = json['answer'];
    final org = json['org'] ?? (old is Map ? old['org'] : null);
    final link = Uri.tryParse(
      '${json['link'] ?? (old is Map ? old['link'] : '')}',
    );
    final key = json['device_key'];
    if (org is! String ||
        org.isEmpty ||
        link == null ||
        !link.hasScheme ||
        key is! String ||
        key.isEmpty) {
      return null;
    }
    final pass = json['pass'] is String ? json['pass'] as String : '';
    return OrgIdentity(
      answer: LinkAnswer(link: link, org: org),
      deviceKey: key,
      pass: pass,
      email: passPerson(pass),
    );
  }
}
