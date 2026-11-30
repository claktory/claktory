#ifndef RUNNER_CORE_GOOGLE_AUTH_H_
#define RUNNER_CORE_GOOGLE_AUTH_H_

// Sign in with Google for an organization on Windows (google_channel.h): the
// rules, apart from Windows itself, so the tests build them anywhere. The
// system's browser opens Google's page with PKCE; Google's answer comes back
// to a listener on 127.0.0.1 (Google's loopback redirect for desktop apps),
// the code is exchanged here, and only the ID token goes back to Dart. The
// same rules as the Mac's and the iPhone's GoogleSignIn.swift.

#include <array>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <vector>

namespace claktory {

// Google's own endpoints: a release build goes nowhere else.
extern const char kGoogleAuthorize[];
extern const char kGoogleToken[];

std::array<uint8_t, 32> Sha256(const std::string& data);

std::string Base64Url(const uint8_t* data, size_t size);

// [value] with everything but RFC 3986's unreserved characters as %XX.
std::string PercentEncode(const std::string& value);

// Where a sign-in may go: Google's two endpoints, whatever was asked; a test
// build also any https page, or a stand-in issuer on this PC (claktory-qa's,
// plain http on loopback).
bool GoogleEndpointsAllowed(const std::string& authorize,
                            const std::string& token, bool test_build);

// One sign-in's request: what goes to Google's page, and what its answer
// must hold.
struct GoogleAuthRequest {
  std::string client_id;
  std::string authorize;
  std::string token;
  std::string nonce;
  std::string login_hint;
  std::string verifier;
  std::string state;
  // The desktop client's secret, when the organization gave one: Google
  // calls it public for a desktop app, but it's never logged or shown.
  std::string client_secret;
  // http://127.0.0.1:<port>/oauth2redirect, where the listener waits.
  std::string redirect;

  // Nullopt when a field isn't one Google takes, the endpoints aren't
  // allowed, or [verifier_bytes] or [state_bytes] aren't 32 random bytes (the
  // system had none to give), so a sign-in never goes with a guessable
  // verifier or state.
  static std::optional<GoogleAuthRequest> Make(
      const std::string& client_id, const std::string& authorize,
      const std::string& token, const std::string& nonce,
      const std::string& login_hint, const std::string& client_secret,
      const std::vector<uint8_t>& verifier_bytes,
      const std::vector<uint8_t>& state_bytes, uint16_t port,
      bool test_build);

  // Google's page: the code, for identity and email only, bound to the
  // nonce; the account picker always, so another account can be chosen.
  std::string Url() const;

  std::string Challenge() const;

  // The form that exchanges [code] for the tokens, with the verifier.
  std::string ExchangeBody(const std::string& code) const;
};

// The redirect's path, for the stand-in issuer as for Google.
extern const char kGoogleRedirectPath[];

struct GoogleCallback {
  // kStray: not this sign-in's answer (another path, another state, not a
  // GET): any program on this PC can reach the listener, so it's answered
  // 400 and the wait goes on.
  enum class Kind { kCode, kDeclined, kFailed, kStray };
  Kind kind = Kind::kStray;
  // The code, or what went wrong, in the app's words.
  std::string value;
};

// What a request to the listener says, from its head (the request line and
// headers): the code, only at the redirect's path with this sign-in's state;
// declined when the person said no on Google's page.
GoogleCallback ReadGoogleCallback(const GoogleAuthRequest& request,
                                  const std::string& head);

// The page the browser gets for this sign-in's answer, and the one a stray
// request gets.
std::string GoogleAnswerPage();
std::string GoogleStrayPage();

struct GoogleTokenAnswer {
  bool ok = false;
  // The ID token, or why there's none.
  std::string value;
};

// The ID token in the token endpoint's answer.
GoogleTokenAnswer ReadGoogleTokenAnswer(int status, const std::string& body);

}  // namespace claktory

#endif  // RUNNER_CORE_GOOGLE_AUTH_H_
