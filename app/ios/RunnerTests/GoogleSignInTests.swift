import Foundation
import Testing

@testable import Runner

/// Sign in with Google (GoogleSignIn.swift): Google's page asked for the
/// code with PKCE and the organization's nonce, the answer taken only for
/// this sign-in, and the code exchanged for the ID token alone.
struct GoogleSignInTests {
  private let google = "123-abc.apps.googleusercontent.com"

  private func request(
    clientId: String = "123-abc.apps.googleusercontent.com", loginHint: String? = nil,
    verifier: String = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk", state: String = "s1"
  ) -> GoogleAuthRequest? {
    GoogleAuthRequest(
      clientId: clientId,
      authorize: URL(string: "https://accounts.google.com/o/oauth2/v2/auth")!,
      token: URL(string: "https://oauth2.googleapis.com/token")!,
      nonce: "n0nce", loginHint: loginHint, verifier: verifier, state: state)
  }

  private func query(_ url: URL) -> [String: String] {
    Dictionary(
      uniqueKeysWithValues: (URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems
        ?? []).map { ($0.name, $0.value ?? "") })
  }

  @Test func theCallbackSchemeIsTheClientIdReversed() {
    #expect(GoogleAuthRequest.scheme(of: google) == "com.googleusercontent.apps.123-abc")
    #expect(GoogleAuthRequest.scheme(of: "claktory-test") == "claktory-test")
    #expect(GoogleAuthRequest.scheme(of: "") == nil)
    #expect(GoogleAuthRequest.scheme(of: "a..b") == nil)
    #expect(GoogleAuthRequest.scheme(of: "x.9abc") == nil)
    #expect(GoogleAuthRequest.scheme(of: "evil/path.com") == nil)
  }

  @Test func aReleaseBuildGoesOnlyToGooglesOwnPages() {
    let google = (GoogleAuthRequest.googleAuthorize, GoogleAuthRequest.googleToken)
    let qa = (
      URL(string: "http://127.0.0.1:19050/authorize")!, URL(string: "http://127.0.0.1:19050/token")!
    )
    let elsewhere = (
      URL(string: "https://evil.example/authorize")!, URL(string: "https://evil.example/token")!
    )
    #expect(GoogleAuthRequest.allowed(authorize: google.0, token: google.1, testBuild: false))
    #expect(!GoogleAuthRequest.allowed(authorize: qa.0, token: qa.1, testBuild: false))
    #expect(!GoogleAuthRequest.allowed(authorize: elsewhere.0, token: elsewhere.1, testBuild: false))
    #expect(!GoogleAuthRequest.allowed(authorize: google.0, token: elsewhere.1, testBuild: false))
    // A test build also takes the QA issuer on this computer, never plain
    // http elsewhere.
    #expect(GoogleAuthRequest.allowed(authorize: qa.0, token: qa.1, testBuild: true))
    #expect(
      !GoogleAuthRequest.allowed(
        authorize: URL(string: "http://example.com/authorize")!, token: qa.1, testBuild: true))
    #expect(
      !GoogleAuthRequest.allowed(
        authorize: URL(string: "ftp://127.0.0.1/authorize")!, token: qa.1, testBuild: true))
  }

  @Test func noRandomnessNoSignIn() {
    #expect(
      GoogleAuthRequest(
        clientId: google, authorize: GoogleAuthRequest.googleAuthorize,
        token: GoogleAuthRequest.googleToken, nonce: "n", loginHint: nil, verifier: nil) == nil)
    #expect(
      GoogleAuthRequest(
        clientId: google, authorize: GoogleAuthRequest.googleAuthorize,
        token: GoogleAuthRequest.googleToken, nonce: "n", loginHint: nil, state: nil) == nil)
  }

  @Test func onlyHttpsAndANonce() {
    #expect(
      GoogleAuthRequest(
        clientId: google, authorize: URL(string: "http://accounts.google.com/auth")!,
        token: URL(string: "https://oauth2.googleapis.com/token")!, nonce: "n", loginHint: nil)
        == nil)
    #expect(
      GoogleAuthRequest(
        clientId: google, authorize: URL(string: "https://accounts.google.com/auth")!,
        token: URL(string: "https://oauth2.googleapis.com/token")!, nonce: "", loginHint: nil)
        == nil)
  }

  @Test func googlesPageIsAskedForACodeWithPkceAndTheNonce() throws {
    let request = try #require(request(loginHint: "cto@urcompany.com"))
    let asked = query(request.url)
    #expect(request.url.host == "accounts.google.com")
    #expect(asked["client_id"] == google)
    #expect(asked["redirect_uri"] == "com.googleusercontent.apps.123-abc:/oauth2redirect")
    #expect(asked["response_type"] == "code")
    #expect(asked["scope"] == "openid email")
    #expect(asked["nonce"] == "n0nce")
    #expect(asked["state"] == "s1")
    #expect(asked["login_hint"] == "cto@urcompany.com")
    // A hint only fills in the chooser: the person still picks the account,
    // and nothing is asked that lasts past this sign-in.
    #expect(asked["prompt"] == "select_account")
    #expect(asked["access_type"] == nil)
    #expect(asked["code_challenge_method"] == "S256")
    // RFC 7636's own example.
    #expect(asked["code_challenge"] == "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")
    #expect(query(try #require(self.request()).url)["login_hint"] == nil)
  }

  @Test func eachSignInHasItsOwnVerifierAndState() throws {
    let one = try #require(
      GoogleAuthRequest(
        clientId: google, authorize: URL(string: "https://accounts.google.com/auth")!,
        token: URL(string: "https://oauth2.googleapis.com/token")!, nonce: "n", loginHint: nil))
    let two = try #require(
      GoogleAuthRequest(
        clientId: google, authorize: URL(string: "https://accounts.google.com/auth")!,
        token: URL(string: "https://oauth2.googleapis.com/token")!, nonce: "n", loginHint: nil))
    #expect(one.verifier != two.verifier)
    #expect(one.state != two.state)
    #expect(one.verifier.count >= 43)
  }

  @Test func theAnswerCountsOnlyForThisSignIn() throws {
    let request = try #require(request())
    let back = "com.googleusercontent.apps.123-abc:/oauth2redirect"
    #expect(request.answer(URL(string: "\(back)?state=s1&code=c0de")!) == .code("c0de"))
    #expect(
      request.answer(URL(string: "\(back)?state=other&code=c0de")!)
        == .failed("Google's answer was for another sign-in."))
    for elsewhere in [
      "elsewhere:/oauth2redirect?state=s1&code=c0de",
      "com.googleusercontent.apps.123-abc:/other?state=s1&code=c0de",
      "com.googleusercontent.apps.123-abc://host/oauth2redirect?state=s1&code=c0de",
    ] {
      #expect(
        request.answer(URL(string: elsewhere)!) == .failed("Google's answer came back somewhere else."))
    }
    #expect(request.answer(URL(string: "\(back)?state=s1&error=access_denied")!) == .declined)
    #expect(
      request.answer(URL(string: "\(back)?state=s1&error=invalid_request")!)
        == .failed("Google said invalid_request."))
    #expect(
      request.answer(URL(string: "\(back)?state=s1")!) == .failed("Google's answer had no code."))
  }

  @Test func theCodeIsExchangedWithTheVerifier() throws {
    let request = try #require(request())
    let exchange = request.exchange("4/c+de")
    #expect(exchange.url?.absoluteString == "https://oauth2.googleapis.com/token")
    #expect(exchange.httpMethod == "POST")
    let body = String(decoding: try #require(exchange.httpBody), as: UTF8.self)
    let form = Dictionary(
      uniqueKeysWithValues: body.split(separator: "&").map {
        let pair = $0.split(separator: "=", maxSplits: 1)
        return (String(pair[0]), String(pair[1]).removingPercentEncoding!)
      })
    #expect(form["code"] == "4/c+de")
    #expect(form["grant_type"] == "authorization_code")
    #expect(form["code_verifier"] == "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")
    #expect(form["redirect_uri"] == "com.googleusercontent.apps.123-abc:/oauth2redirect")
    #expect(form["client_id"] == google)
    #expect(body.contains("4%2Fc%2Bde"))
  }

  @Test func onlyTheIdTokenComesBack() {
    let ok = Data(#"{"access_token":"ya29","id_token":"eyJ.x.y","expires_in":3599}"#.utf8)
    #expect(GoogleAuthRequest.idToken(status: 200, body: ok) == .success("eyJ.x.y"))
    let refused = Data(#"{"error":"invalid_grant","error_description":"Bad Request"}"#.utf8)
    #expect(
      GoogleAuthRequest.idToken(status: 400, body: refused)
        == .failure(GoogleSignInFailure(message: "Google refused the sign-in: Bad Request")))
    #expect(
      GoogleAuthRequest.idToken(status: 200, body: Data(#"{"access_token":"ya29"}"#.utf8))
        == .failure(GoogleSignInFailure(message: "Google's sign-in answered 200.")))
    #expect(
      GoogleAuthRequest.idToken(status: 502, body: Data())
        == .failure(GoogleSignInFailure(message: "Google's sign-in answered 502.")))
  }
}
