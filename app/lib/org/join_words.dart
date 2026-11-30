// What joining an organization says when it doesn't get in: by the
// refusal's code alone (03's list, the door's, and the link's own), never
// the organization's message.

/// What the step's primary does.
enum JoinAction {
  /// Back to Join, to sign in with Google again.
  tryAgain,

  /// Google's account chooser again.
  anotherAccount,

  /// Nothing more to do here.
  close,
}

class JoinProblem {
  const JoinProblem(this.title, this.body, this.action);
  final String title;
  final String body;
  final JoinAction action;

  /// The primary's words.
  String get primary => switch (action) {
    JoinAction.tryAgain => 'Try again',
    JoinAction.anotherAccount => 'Use another account',
    JoinAction.close => 'Close',
  };

  /// Whether Cancel shows beside it: not when Close is all there is.
  bool get cancel => action != JoinAction.close;
}

/// [code]'s words for [org] ("Acme"), the account that signed in
/// ([email], when known) and this device ([device]: "Mac", "iPhone").
JoinProblem joinProblem(
  String code, {
  required String org,
  required String device,
  String email = '',
}) {
  final account = email.isEmpty ? 'This account' : email;
  return switch (code) {
    'bad_proof' || 'used_proof' => const JoinProblem(
      "Couldn't confirm your Google sign-in",
      'Try signing in again.',
      JoinAction.tryAgain,
    ),
    'stale_proof' || 'clock_skew' => JoinProblem(
      "Couldn't confirm your Google sign-in",
      "Check that this $device's date and time are right, then try again.",
      JoinAction.tryAgain,
    ),
    'unverified_email' => JoinProblem(
      "$account isn't verified",
      "Google hasn't confirmed this email address yet. Confirm it with "
          'Google, or sign in with another account.',
      JoinAction.anotherAccount,
    ),
    'not_admitted' => JoinProblem(
      "$account can't join $org",
      '$org only lets in accounts its admins chose. Sign in with your $org '
          'account, or ask an admin at $org.',
      JoinAction.anotherAccount,
    ),
    'removed' => JoinProblem(
      '$account is no longer in $org',
      "An admin at $org removed this account. If that's a mistake, ask them.",
      JoinAction.close,
    ),
    'device_limit' => JoinProblem(
      "You're at $org's device limit",
      'Ask an admin at $org to remove one you no longer use.',
      JoinAction.close,
    ),
    'no_seat' => JoinProblem(
      '$org is full',
      'An admin at $org can make room for more people.',
      JoinAction.close,
    ),
    'revoked' => JoinProblem(
      'This $device was removed from $org',
      "An admin at $org removed it. Ask them if that's a mistake.",
      JoinAction.close,
    ),
    'not_set_up' => JoinProblem(
      "$org isn't ready for people yet",
      "Its admin hasn't chosen who can join. Try again later, or ask an "
          'admin at $org.',
      JoinAction.close,
    ),
    'busy' => JoinProblem(
      'Too many devices are waiting for $org',
      'Try again once an admin at $org has allowed some.',
      JoinAction.tryAgain,
    ),
    'later' => JoinProblem(
      "$org can't let anyone in right now",
      'Try again in a few minutes. If it keeps happening, ask an admin at '
          '$org.',
      JoinAction.tryAgain,
    ),
    // The door couldn't check the sign-in just now (Google's keys out of
    // reach): nothing about the person.
    'unavailable' => JoinProblem(
      "$org can't let anyone in right now",
      'Try again in a moment.',
      JoinAction.tryAgain,
    ),
    // A step only a later version of the app knows.
    'update_needed' => JoinProblem(
      'Update this app to finish joining $org',
      "This version doesn't know a step $org asks for. Update it, then join "
          'again.',
      JoinAction.close,
    ),
    'too_many' || 'rate_limited' => const JoinProblem(
      'Too many tries',
      'Wait a minute, then try again.',
      JoinAction.tryAgain,
    ),
    'unreachable' => JoinProblem(
      "Can't reach $org",
      "$org's Claktory isn't answering. Try again in a few minutes.",
      JoinAction.tryAgain,
    ),
    _ => JoinProblem(
      "Couldn't join $org",
      "Something went wrong on $org's side. Try again, or ask an admin at "
          '$org.',
      JoinAction.tryAgain,
    ),
  };
}

/// When Google's sheet couldn't sign in: its own words ([message]).
JoinProblem signInProblem(String message) =>
    JoinProblem("Couldn't sign in with Google", message, JoinAction.tryAgain);

/// When this device couldn't keep what [org] answered.
JoinProblem keepProblem({required String org, required String device}) =>
    JoinProblem(
      "Couldn't save $org on this $device",
      "Claktory couldn't keep its sign-in. Try again.",
      JoinAction.tryAgain,
    );

/// When joining failed on this device itself, before [org] answered.
JoinProblem hereProblem({required String org, required String device}) =>
    JoinProblem(
      "Couldn't join $org",
      'Something went wrong on this $device. Try again.',
      JoinAction.tryAgain,
    );

/// [text] for showing, a host's or an email's lines breaking only before
/// a dot or after an @, never inside a word, at any text size: a
/// zero-width break there, none at a sentence's full stop.
String breakingAtDots(String text) => text
    .replaceAllMapped(RegExp(r'(?<=\S)\.(?=\S)'), (_) => '\u200B.')
    .replaceAllMapped(RegExp(r'@(?=\S)'), (_) => '@\u200B');
