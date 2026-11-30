// An organization's join link, `https://<label>.claktory.com/join`, however it
// reaches the app: Android's App Link, the iPhone's Universal Link, or
// `claktory://join?link=<that link>` on a Mac or a PC. Every way in is
// checked here, once: what passes opens Add a Claktory at Join for it and
// goes no further without the person; another claktory.com address goes
// back to the browser.
import 'package:flutter/services.dart';

import '../links.dart' show linkSchemes;

/// The domain whose subdomains are organizations' links.
const orgLinkDomain = 'claktory.com';

/// The path of every organization's join link.
const orgJoinPath = '/join';

/// Subdomains of claktory.com that are never an organization's link: the
/// same list provisioning refuses for an organization.
const reservedOrgLabels = {
  'www', 'account', 'auth', 'relay', 'push', 'review', 'review-account', //
  'staging-account', 'door', 'link', 'api', 'app', 'apps', 'admin', 'mail',
  'email', 'status', 'docs', 'download', 'downloads', 'install', 'update',
  'updates', 'releases', 'cdn', 'static', 'assets', 'help', 'support',
  'blog', 'security', 'qa', 'dev', 'staging', 'test', 'demo', 'beta',
  'login', 'signin', 'sso', 'id', 'claktory', 'mx', 'smtp', 'imap', 'pop',
  'pop3', 'webmail', 'autodiscover', 'autoconfig', 'ns', 'ns1', 'ns2',
  'ftp', 'wpad', 'localhost',
};

/// Beginnings of a label that are never an organization's link, whatever
/// follows.
const reservedOrgLabelPrefixes = {
  'door-', 'link-', 'relay-', 'push-', 'auth-', 'claktory-', 'xn--', //
};

final _label = RegExp(r'^[a-z0-9]([a-z0-9-]*[a-z0-9])?$');

/// Whether [label] can be an organization's: one DNS label of 3 to 63
/// letters, digits and inner hyphens, reserved neither by name nor by
/// prefix.
bool isOrgLabel(String label) {
  final lower = label.toLowerCase();
  return lower.length >= 3 &&
      lower.length <= 63 &&
      _label.hasMatch(lower) &&
      !reservedOrgLabels.contains(lower) &&
      !reservedOrgLabelPrefixes.any(lower.startsWith);
}

/// The organization's link [link] opens, as
/// `https://<label>.claktory.com/join`; null when it isn't one. An https
/// link must be exactly that; a `claktory://join?link=` link carries one,
/// and nothing else, in `link`. Windows hands the app such a link with a
/// slash after `join` (`claktory://join/?link=`), which is the same link.
Uri? orgJoinLink(Uri link) {
  if (link.scheme == 'https') return _joinLink(link);
  if (!linkSchemes.contains(link.scheme) ||
      link.host != 'join' ||
      link.hasPort ||
      link.userInfo.isNotEmpty ||
      (link.path.isNotEmpty && link.path != '/') ||
      link.hasFragment) {
    return null;
  }
  final Map<String, List<String>> fields;
  try {
    fields = link.queryParametersAll;
  } on FormatException {
    return null;
  } on ArgumentError {
    return null;
  }
  final carried = fields['link'];
  if (fields.length != 1 || carried == null || carried.length != 1) {
    return null;
  }
  final inner = Uri.tryParse(carried.single);
  return inner == null || inner.scheme != 'https' ? null : _joinLink(inner);
}

Uri? _joinLink(Uri link) {
  if (link.userInfo.isNotEmpty ||
      link.hasPort ||
      link.hasQuery ||
      link.hasFragment ||
      link.path != orgJoinPath) {
    return null;
  }
  final host = link.host.toLowerCase();
  if (!host.endsWith('.$orgLinkDomain')) return null;
  final label = host.substring(0, host.length - orgLinkDomain.length - 1);
  if (!isOrgLabel(label)) return null;
  return Uri(scheme: 'https', host: '$label.$orgLinkDomain', path: orgJoinPath);
}

/// Whether [link] is exactly `https://claktory.com/join`: the join path
/// with no organization in it, which opens Join's form for the person to
/// give their organization's link.
bool isBareJoinLink(Uri link) =>
    link.scheme == 'https' &&
    link.host.toLowerCase() == orgLinkDomain &&
    link.path == orgJoinPath &&
    link.userInfo.isEmpty &&
    !link.hasPort &&
    !link.hasQuery &&
    !link.hasFragment;

/// Whether [link] is an https address on a subdomain of claktory.com that
/// isn't an organization's link, or claktory.com/join with more on it than
/// [isBareJoinLink] takes: the app was opened with it only because it
/// claims them, so it goes back to the browser ([openInBrowser]).
bool belongsInBrowser(Uri link) {
  if (link.scheme != 'https') return false;
  final host = link.host.toLowerCase();
  if (host.endsWith('.$orgLinkDomain')) return orgJoinLink(link) == null;
  return host == orgLinkDomain &&
      link.path == orgJoinPath &&
      !isBareJoinLink(link);
}

/// Opens [link] in the browser, never in this app, where the platform can
/// (`factory/links`' browse); elsewhere nothing happens.
Future<void> openInBrowser(Uri link) async {
  try {
    await const MethodChannel(
      'factory/links',
    ).invokeMethod<void>('browse', link.toString());
  } on PlatformException {
    // No browser to take it: nothing more to do with it.
  } on MissingPluginException {
    // A platform without it.
  }
}
