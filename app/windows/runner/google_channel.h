#ifndef RUNNER_GOOGLE_CHANNEL_H_
#define RUNNER_GOOGLE_CHANNEL_H_

#include <flutter/binary_messenger.h>
#include <flutter/encodable_value.h>
#include <flutter/method_channel.h>
#include <windows.h>

#include <memory>
#include <string>

// factory/google on Windows: Sign in with Google for an organization
// (app/lib/org/google_sign_in.dart), the Mac's and the iPhone's
// GoogleSignIn.swift's counterpart. Google's own page opens in the person's
// browser, never a web view of the app's, with PKCE and the organization's
// desktop client; its answer comes back to a listener on 127.0.0.1
// (google_loopback.h); the code is exchanged here, with no cookies and no
// cache, and only the ID token goes back. Nothing of it is logged or kept.
//
// "idToken" ({clientId, clientSecret?, authorize, token, nonce, loginHint?})
// → the ID token. Fails with "cancelled" when the person declines on
// Google's page or the app's Cancel closes it, "busy" while another sign-in
// waits, and "failed" with what went wrong otherwise. "cancel" ends the
// sign-in waiting now, its "idToken" answered "cancelled"; the browser's tab
// stays, as only the person can close it. A release build only ever goes
// to Google's own pages (core/google_auth.h).
class GoogleChannel {
 public:
  // [window] gets kGoogleSignInDoneMessage when a sign-in ends.
  GoogleChannel(flutter::BinaryMessenger* messenger, HWND window);
  ~GoogleChannel();

  // A sign-in ended: answers its call, and brings the window forward. From
  // the window's kGoogleSignInDoneMessage.
  void Done(WPARAM sign_in);

  struct SignIn;

 private:
  void Handle(const flutter::MethodCall<flutter::EncodableValue>& call,
              std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>>
                  result);

  // Answers the sign-in waiting now, once.
  void Answer(const std::string& code, const std::string& message);

  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> channel_;
  HWND window_;
  std::shared_ptr<SignIn> current_;
  std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> pending_;
  WPARAM next_ = 1;
};

#endif  // RUNNER_GOOGLE_CHANNEL_H_
