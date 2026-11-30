// Sign in with Google for an organization (app/lib/org/google_sign_in.dart),
// on the iPhone, the iPad and the Mac: the Mac's Runner builds this same
// file. Google's own sign-in page in the system's sheet
// (ASWebAuthenticationSession), never a web view of the app's, with PKCE;
// the code is exchanged here and only Google's ID token goes back.
//
// The client id comes with each sign-in, from the organization, so a
// company's own Google client works as well as Claktory's: the sheet takes
// its callback scheme at run time, with nothing in Info.plist.
//
// factory/google: "idToken" ({clientId, authorize, token, nonce,
// loginHint?}) → the ID token. Fails with "cancelled" when the person
// closes the sheet or declines on Google's page, "busy" while another
// sign-in is open, and "failed" with what went wrong otherwise. "cancel"
// closes the sheet open now, its "idToken" answered "cancelled".
// A release build only ever goes to Google's own pages.
//
// A test build asked with "follow": true, to the QA issuer on this computer
// only, follows its page's redirect itself instead of opening the sheet: an
// end-to-end test can't tap the system's "Wants to Use … to Sign In". The
// callback is checked and the code exchanged exactly as from the sheet.

import AuthenticationServices
import CryptoKit
import Foundation

#if os(macOS)
  import FlutterMacOS
#else
  import Flutter
  import UIKit
#endif

/// One sign-in's request: what goes to Google's page, and what its answer
/// must hold.
struct GoogleAuthRequest {
  let clientId: String
  let authorize: URL
  let token: URL
  let nonce: String
  let loginHint: String?
  let verifier: String
  let state: String

  init?(
    clientId: String, authorize: URL, token: URL, nonce: String, loginHint: String?,
    verifier: String? = GoogleAuthRequest.random(), state: String? = GoogleAuthRequest.random()
  ) {
    guard GoogleAuthRequest.scheme(of: clientId) != nil, !nonce.isEmpty,
      GoogleAuthRequest.allowed(authorize: authorize, token: token),
      let verifier, let state
    else { return nil }
    self.clientId = clientId
    self.authorize = authorize
    self.token = token
    self.nonce = nonce
    self.loginHint = loginHint?.isEmpty == true ? nil : loginHint
    self.verifier = verifier
    self.state = state
  }

  static let googleAuthorize = URL(string: "https://accounts.google.com/o/oauth2/v2/auth")!
  static let googleToken = URL(string: "https://oauth2.googleapis.com/token")!

  #if DEBUG
    static let testBuild = true
  #else
    static let testBuild = false
  #endif

  /// Where the sign-in may go: Google's own pages, whatever was asked;
  /// a test build also any https page, or the QA issuer on this computer
  /// (claktory-qa's, plain http on loopback).
  static func allowed(authorize: URL, token: URL, testBuild: Bool = GoogleAuthRequest.testBuild) -> Bool {
    guard testBuild else { return authorize == googleAuthorize && token == googleToken }
    return reachable(authorize) && reachable(token)
  }

  private static func reachable(_ url: URL) -> Bool {
    url.scheme == "https"
      || url.scheme == "http" && ["127.0.0.1", "localhost"].contains(url.host ?? "")
  }

  /// The callback's scheme: the client id's parts reversed, as Google
  /// gives an iOS client ("123-abc.apps.googleusercontent.com" →
  /// "com.googleusercontent.apps.123-abc"); nil when that's no scheme.
  static func scheme(of clientId: String) -> String? {
    let scheme = clientId.split(separator: ".", omittingEmptySubsequences: false)
      .reversed().joined(separator: ".").lowercased()
    guard let first = scheme.unicodeScalars.first,
      CharacterSet.lowercaseLetters.contains(first),
      scheme.unicodeScalars.allSatisfy({
        CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyz0123456789+-.").contains($0)
      }),
      !scheme.contains("..")
    else { return nil }
    return scheme
  }

  /// Whether its page is the QA issuer on this computer, never Google's.
  var onLoopback: Bool {
    authorize.scheme == "http" && ["127.0.0.1", "localhost"].contains(authorize.host ?? "")
  }

  var callbackScheme: String { GoogleAuthRequest.scheme(of: clientId)! }

  var redirect: String { "\(callbackScheme):/oauth2redirect" }

  /// Google's page: the code, for identity and email only, bound to this
  /// sign-in's nonce; the account picker, so another account can be chosen.
  var url: URL {
    var parts = URLComponents(url: authorize, resolvingAgainstBaseURL: false)!
    parts.queryItems =
      (parts.queryItems ?? []) + [
        URLQueryItem(name: "client_id", value: clientId),
        URLQueryItem(name: "redirect_uri", value: redirect),
        URLQueryItem(name: "response_type", value: "code"),
        URLQueryItem(name: "scope", value: "openid email"),
        URLQueryItem(name: "code_challenge", value: challenge),
        URLQueryItem(name: "code_challenge_method", value: "S256"),
        URLQueryItem(name: "state", value: state),
        URLQueryItem(name: "nonce", value: nonce),
        URLQueryItem(name: "prompt", value: "select_account"),
      ] + (loginHint.map { [URLQueryItem(name: "login_hint", value: $0)] } ?? [])
    return parts.url!
  }

  var challenge: String { GoogleAuthRequest.base64url(Data(SHA256.hash(data: Data(verifier.utf8)))) }

  enum Answer: Equatable {
    case code(String)
    case declined
    case failed(String)
  }

  /// What Google's page answered at [callback]: the code, only for this
  /// sign-in (its state); declined when the person said no there.
  func answer(_ callback: URL) -> Answer {
    guard callback.scheme?.lowercased() == callbackScheme, callback.host == nil,
      callback.path == "/oauth2redirect",
      let items = URLComponents(url: callback, resolvingAgainstBaseURL: false)?.queryItems
    else { return .failed("Google's answer came back somewhere else.") }
    func item(_ name: String) -> String? { items.first { $0.name == name }?.value }
    guard item("state") == state else {
      return .failed("Google's answer was for another sign-in.")
    }
    if let error = item("error") {
      return error == "access_denied" ? .declined : .failed("Google said \(error).")
    }
    guard let code = item("code"), !code.isEmpty else {
      return .failed("Google's answer had no code.")
    }
    return .code(code)
  }

  /// The code's exchange for the tokens, with this sign-in's verifier.
  func exchange(_ code: String) -> URLRequest {
    var request = URLRequest(url: token)
    request.httpMethod = "POST"
    request.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
    let form: [(String, String)] = [
      ("code", code),
      ("client_id", clientId),
      ("redirect_uri", redirect),
      ("grant_type", "authorization_code"),
      ("code_verifier", verifier),
    ]
    request.httpBody = form.map { "\($0.0)=\(GoogleAuthRequest.formEncoded($0.1))" }
      .joined(separator: "&").data(using: .utf8)
    return request
  }

  /// The ID token in the token endpoint's answer, or why there's none.
  static func idToken(status: Int, body: Data) -> Result<String, GoogleSignInFailure> {
    let json = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any]
    if status == 200, let token = json?["id_token"] as? String, !token.isEmpty {
      return .success(token)
    }
    let said = (json?["error_description"] as? String) ?? (json?["error"] as? String)
    return .failure(
      GoogleSignInFailure(
        message: said.map { "Google refused the sign-in: \($0)" }
          ?? "Google's sign-in answered \(status)."))
  }

  /// 32 random bytes, base64url; nil when the system has none to give, so
  /// a sign-in never goes with a guessable verifier or state.
  static func random() -> String? {
    var bytes = [UInt8](repeating: 0, count: 32)
    guard SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess else {
      return nil
    }
    return base64url(Data(bytes))
  }

  static func base64url(_ data: Data) -> String {
    data.base64EncodedString()
      .replacingOccurrences(of: "+", with: "-")
      .replacingOccurrences(of: "/", with: "_")
      .replacingOccurrences(of: "=", with: "")
  }

  private static func formEncoded(_ value: String) -> String {
    var allowed = CharacterSet.alphanumerics
    allowed.insert(charactersIn: "-._~")
    return value.addingPercentEncoding(withAllowedCharacters: allowed) ?? value
  }
}

struct GoogleSignInFailure: Error, Equatable {
  let message: String
}

final class GoogleSignIn: NSObject, ASWebAuthenticationPresentationContextProviding {
  /// Kept for the app's lifetime, once registered.
  private static var shared: GoogleSignIn?

  static func register(with messenger: FlutterBinaryMessenger) {
    shared = GoogleSignIn(messenger: messenger)
  }

  private let channel: FlutterMethodChannel

  /// The sign-in open now: one at a time.
  private var session: ASWebAuthenticationSession?

  /// Its answer, until it's given.
  private var pending: FlutterResult?

  /// The code's exchange: nothing of Google's answer kept, no cookies, no
  /// cache.
  private let exchanges: URLSession = {
    let configuration = URLSessionConfiguration.ephemeral
    configuration.urlCache = nil
    configuration.httpCookieStorage = nil
    configuration.httpShouldSetCookies = false
    return URLSession(configuration: configuration)
  }()

  /// Answers the sign-in open now, once.
  private func answer(_ value: Any?) {
    let result = pending
    pending = nil
    result?(value)
  }

  private init(messenger: FlutterBinaryMessenger) {
    channel = FlutterMethodChannel(name: "factory/google", binaryMessenger: messenger)
    super.init()
    channel.setMethodCallHandler { [weak self] call, result in
      self?.handle(call, result)
    }
  }

  private func handle(_ call: FlutterMethodCall, _ result: @escaping FlutterResult) {
    if call.method == "cancel" {
      // The app's own Cancel: the sheet closes, and the sign-in is cancelled.
      session?.cancel()
      session = nil
      answer(FlutterError(code: "cancelled", message: nil, details: nil))
      result(nil)
      return
    }
    guard call.method == "idToken" else {
      result(FlutterMethodNotImplemented)
      return
    }
    let args = call.arguments as? [String: Any] ?? [:]
    guard let clientId = args["clientId"] as? String,
      let authorize = (args["authorize"] as? String).flatMap(URL.init(string:)),
      let token = (args["token"] as? String).flatMap(URL.init(string:)),
      let nonce = args["nonce"] as? String,
      let request = GoogleAuthRequest(
        clientId: clientId, authorize: authorize, token: token, nonce: nonce,
        loginHint: args["loginHint"] as? String)
    else {
      result(FlutterError(code: "failed", message: "This sign-in isn't set up right.", details: nil))
      return
    }
    guard pending == nil else {
      result(FlutterError(code: "busy", message: "Another sign-in is open.", details: nil))
      return
    }
    pending = result
    #if DEBUG
      if args["follow"] as? Bool == true, request.onLoopback {
        follow(request)
        return
      }
    #endif
    let session = ASWebAuthenticationSession(
      url: request.url, callbackURLScheme: request.callbackScheme
    ) { [weak self] callback, error in
      DispatchQueue.main.async {
        guard let self, self.pending != nil else { return }
        self.session = nil
        if let error = error as? ASWebAuthenticationSessionError, error.code == .canceledLogin {
          self.answer(FlutterError(code: "cancelled", message: nil, details: nil))
          return
        }
        guard let callback else {
          self.answer(
            FlutterError(
              code: "failed",
              message: error?.localizedDescription ?? "Google's sign-in didn't answer.",
              details: nil))
          return
        }
        self.called(back: callback, for: request)
      }
    }
    session.presentationContextProvider = self
    self.session = session
    if !session.start() {
      self.session = nil
      answer(FlutterError(code: "failed", message: "Google's sign-in couldn't open.", details: nil))
    }
  }

  /// The page's answer at the callback, from the sheet or followed.
  private func called(back callback: URL, for request: GoogleAuthRequest) {
    switch request.answer(callback) {
    case .declined:
      answer(FlutterError(code: "cancelled", message: nil, details: nil))
    case .failed(let why):
      answer(FlutterError(code: "failed", message: why, details: nil))
    case .code(let code):
      exchange(request, code)
    }
  }

  #if DEBUG
    /// The QA issuer's page, asked here: where it redirects is the callback.
    private func follow(_ request: GoogleAuthRequest) {
      let stop = StopAtRedirect()
      let session = URLSession(configuration: .ephemeral, delegate: stop, delegateQueue: nil)
      session.dataTask(with: request.url) { [weak self] _, response, error in
        let location = (response as? HTTPURLResponse)?.value(forHTTPHeaderField: "Location")
        DispatchQueue.main.async {
          guard let self, self.pending != nil else { return }
          guard let callback = location.flatMap(URL.init(string:)) else {
            self.answer(
              FlutterError(
                code: "failed",
                message: error?.localizedDescription ?? "The test issuer didn't redirect.",
                details: nil))
            return
          }
          self.called(back: callback, for: request)
        }
      }.resume()
      session.finishTasksAndInvalidate()
    }
  #endif

  private func exchange(_ request: GoogleAuthRequest, _ code: String) {
    exchanges.dataTask(with: request.exchange(code)) { [weak self] data, response, error in
      let outcome: Result<String, GoogleSignInFailure>
      if let error {
        outcome = .failure(GoogleSignInFailure(message: error.localizedDescription))
      } else {
        outcome = GoogleAuthRequest.idToken(
          status: (response as? HTTPURLResponse)?.statusCode ?? 0, body: data ?? Data())
      }
      DispatchQueue.main.async {
        switch outcome {
        case .success(let token): self?.answer(token)
        case .failure(let failure):
          self?.answer(FlutterError(code: "failed", message: failure.message, details: nil))
        }
      }
    }.resume()
  }

  func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
    #if os(macOS)
      return NSApplication.shared.keyWindow ?? NSApplication.shared.windows.first ?? ASPresentationAnchor()
    #else
      let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
      let active = scenes.first { $0.activationState == .foregroundActive } ?? scenes.first
      return active?.keyWindow ?? active?.windows.first ?? ASPresentationAnchor()
    #endif
  }
}

#if DEBUG
  /// Stops at a redirect, so its Location is read rather than followed.
  private final class StopAtRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(
      _ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
      newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
    ) {
      completionHandler(nil)
    }
  }
#endif
