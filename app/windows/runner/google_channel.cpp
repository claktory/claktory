#include "google_channel.h"

#include <bcrypt.h>
#include <flutter/standard_method_codec.h>
#include <shellapi.h>
#include <winhttp.h>

#include <atomic>
#include <chrono>
#include <optional>
#include <thread>
#include <utility>
#include <variant>
#include <vector>

#include "app_messages.h"
#include "core/google_auth.h"
#include "google_loopback.h"
#include "utils.h"

using flutter::EncodableMap;
using flutter::EncodableValue;

namespace {

// A debug build also signs in at a stand-in issuer (claktory-qa's); a
// release or profile build only ever at Google (core/google_auth.h).
#ifdef NDEBUG
constexpr bool kTestBuild = false;
#else
constexpr bool kTestBuild = true;
#endif

// How long Google's answer is waited for.
constexpr std::chrono::minutes kMostWait{5};

// The most of the token endpoint's answer read.
constexpr size_t kMostAnswer = 256 * 1024;

// 32 bytes from the system's secure random; none when it has none to give.
std::vector<uint8_t> RandomBytes() {
  std::vector<uint8_t> bytes(32);
  if (!BCRYPT_SUCCESS(::BCryptGenRandom(nullptr, bytes.data(),
                                        static_cast<ULONG>(bytes.size()),
                                        BCRYPT_USE_SYSTEM_PREFERRED_RNG))) {
    return {};
  }
  return bytes;
}

std::optional<std::string> Text(const EncodableMap& arguments,
                                const char* key) {
  auto found = arguments.find(EncodableValue(key));
  if (found == arguments.end()) return std::nullopt;
  if (const auto* text = std::get_if<std::string>(&found->second)) return *text;
  return std::nullopt;
}

class Handles {
 public:
  ~Handles() {
    for (auto it = open_.rbegin(); it != open_.rend(); ++it) {
      ::WinHttpCloseHandle(*it);
    }
  }
  HINTERNET Keep(HINTERNET handle) {
    if (handle != nullptr) open_.push_back(handle);
    return handle;
  }

 private:
  std::vector<HINTERNET> open_;
};

claktory::GoogleTokenAnswer Unreachable() {
  return claktory::GoogleTokenAnswer{
      false,
      "Couldn't reach Google's sign-in. Check your connection and try again."};
}

// [code] exchanged for the tokens at the request's token endpoint: no
// cookies, no redirect followed, no credentials of Windows' own sent, and
// nothing cached. Only the ID token is kept from the answer.
claktory::GoogleTokenAnswer Exchange(const claktory::GoogleAuthRequest& request,
                                     const std::string& code) {
  std::wstring url = Utf16FromUtf8(request.token);
  URL_COMPONENTS parts{};
  parts.dwStructSize = sizeof(parts);
  parts.dwHostNameLength = static_cast<DWORD>(-1);
  parts.dwUrlPathLength = static_cast<DWORD>(-1);
  parts.dwExtraInfoLength = static_cast<DWORD>(-1);
  if (!::WinHttpCrackUrl(url.c_str(), 0, 0, &parts)) return Unreachable();
  std::wstring host(parts.lpszHostName, parts.dwHostNameLength);
  std::wstring path(parts.lpszUrlPath, parts.dwUrlPathLength);
  if (parts.lpszExtraInfo != nullptr) {
    path.append(parts.lpszExtraInfo, parts.dwExtraInfoLength);
  }
  Handles handles;
  HINTERNET session = handles.Keep(::WinHttpOpen(
      L"Claktory", WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_NO_PROXY_NAME,
      WINHTTP_NO_PROXY_BYPASS, 0));
  if (session == nullptr) return Unreachable();
  ::WinHttpSetTimeouts(session, 10000, 10000, 30000, 30000);
  HINTERNET connection =
      handles.Keep(::WinHttpConnect(session, host.c_str(), parts.nPort, 0));
  if (connection == nullptr) return Unreachable();
  DWORD flags = WINHTTP_FLAG_REFRESH;
  if (parts.nScheme == INTERNET_SCHEME_HTTPS) flags |= WINHTTP_FLAG_SECURE;
  HINTERNET call = handles.Keep(::WinHttpOpenRequest(
      connection, L"POST", path.c_str(), nullptr, WINHTTP_NO_REFERER,
      WINHTTP_DEFAULT_ACCEPT_TYPES, flags));
  if (call == nullptr) return Unreachable();
  DWORD features = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS |
                   WINHTTP_DISABLE_AUTHENTICATION;
  ::WinHttpSetOption(call, WINHTTP_OPTION_DISABLE_FEATURE, &features,
                     sizeof(features));
  std::string body = request.ExchangeBody(code);
  const wchar_t kHeaders[] =
      L"Content-Type: application/x-www-form-urlencoded\r\n"
      L"Accept: application/json\r\n";
  BOOL sent = ::WinHttpSendRequest(call, kHeaders, static_cast<DWORD>(-1L),
                                   body.data(), static_cast<DWORD>(body.size()),
                                   static_cast<DWORD>(body.size()), 0);
  ::SecureZeroMemory(body.data(), body.size());
  if (!sent || !::WinHttpReceiveResponse(call, nullptr)) return Unreachable();
  DWORD status = 0;
  DWORD size = sizeof(status);
  ::WinHttpQueryHeaders(call, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                        WINHTTP_HEADER_NAME_BY_INDEX, &status, &size,
                        WINHTTP_NO_HEADER_INDEX);
  std::string answer;
  char buffer[4096];
  DWORD read = 0;
  while (answer.size() < kMostAnswer &&
         ::WinHttpReadData(call, buffer, sizeof(buffer), &read) && read > 0) {
    answer.append(buffer, read);
  }
  claktory::GoogleTokenAnswer token =
      claktory::ReadGoogleTokenAnswer(static_cast<int>(status), answer);
  ::SecureZeroMemory(answer.data(), answer.size());
  ::SecureZeroMemory(buffer, sizeof(buffer));
  return token;
}

}  // namespace

struct GoogleChannel::SignIn {
  WPARAM id = 0;
  claktory::GoogleAuthRequest request;
  std::unique_ptr<GoogleLoopback> loopback;
  std::atomic<bool> cancelled{false};
  // Set by the sign-in's thread before it posts kGoogleSignInDoneMessage:
  // empty for the ID token in [value], else the error's code.
  std::string error;
  std::string value;
};

GoogleChannel::GoogleChannel(flutter::BinaryMessenger* messenger, HWND window)
    : window_(window) {
  channel_ = std::make_unique<flutter::MethodChannel<EncodableValue>>(
      messenger, "factory/google",
      &flutter::StandardMethodCodec::GetInstance());
  channel_->SetMethodCallHandler(
      [this](const auto& call, auto result) { Handle(call, std::move(result)); });
}

GoogleChannel::~GoogleChannel() {
  channel_->SetMethodCallHandler(nullptr);
  if (current_) current_->cancelled = true;
}

void GoogleChannel::Answer(const std::string& code,
                           const std::string& message) {
  if (auto result = std::move(pending_)) result->Error(code, message);
  if (current_) current_->cancelled = true;
  current_ = nullptr;
}

void GoogleChannel::Handle(
    const flutter::MethodCall<EncodableValue>& call,
    std::unique_ptr<flutter::MethodResult<EncodableValue>> result) {
  if (call.method_name() == "cancel") {
    Answer("cancelled", "");
    result->Success();
    return;
  }
  if (call.method_name() != "idToken") {
    result->NotImplemented();
    return;
  }
  if (pending_) {
    result->Error("busy", "Another sign-in is open.");
    return;
  }
  const auto* arguments = std::get_if<EncodableMap>(call.arguments());
  std::optional<std::string> client_id, authorize, token, nonce;
  std::string client_secret, login_hint;
  if (arguments != nullptr) {
    client_id = Text(*arguments, "clientId");
    authorize = Text(*arguments, "authorize");
    token = Text(*arguments, "token");
    nonce = Text(*arguments, "nonce");
    client_secret = Text(*arguments, "clientSecret").value_or("");
    login_hint = Text(*arguments, "loginHint").value_or("");
  }
  const char kNotSetUp[] = "This sign-in isn't set up right.";
  if (!client_id || !authorize || !token || !nonce) {
    result->Error("failed", kNotSetUp);
    return;
  }
  std::string why;
  std::unique_ptr<GoogleLoopback> loopback = GoogleLoopback::Open(&why);
  if (!loopback) {
    result->Error("failed", why);
    return;
  }
  std::optional<claktory::GoogleAuthRequest> request =
      claktory::GoogleAuthRequest::Make(
          *client_id, *authorize, *token, *nonce, login_hint, client_secret,
          RandomBytes(), RandomBytes(), loopback->port(), kTestBuild);
  if (!request) {
    result->Error("failed", kNotSetUp);
    return;
  }
  std::wstring page = Utf16FromUtf8(request->Url());
  SHELLEXECUTEINFOW open{};
  open.cbSize = sizeof(open);
  open.fMask = SEE_MASK_NOASYNC;
  open.lpVerb = L"open";
  open.lpFile = page.c_str();
  open.nShow = SW_SHOWNORMAL;
  if (!::ShellExecuteExW(&open)) {
    result->Error("failed", "Google's sign-in couldn't open.");
    return;
  }
  auto sign_in = std::make_shared<SignIn>();
  sign_in->id = next_++;
  sign_in->request = std::move(*request);
  sign_in->loopback = std::move(loopback);
  current_ = sign_in;
  pending_ = std::move(result);
  HWND window = window_;
  std::thread([sign_in, window]() {
    GoogleLoopback::Waited waited = sign_in->loopback->Wait(
        sign_in->request, sign_in->cancelled, kMostWait);
    sign_in->loopback.reset();
    switch (waited.end) {
      case GoogleLoopback::End::kCancelled:
        sign_in->error = "cancelled";
        break;
      case GoogleLoopback::End::kTimedOut:
        sign_in->error = "failed";
        sign_in->value = "Sign in with Google took too long. Try again.";
        break;
      case GoogleLoopback::End::kTooMany:
        sign_in->error = "failed";
        sign_in->value =
            "Something else on this PC interfered with signing in, so "
            "Claktory stopped it. Try again.";
        break;
      case GoogleLoopback::End::kFailed:
        sign_in->error = "failed";
        sign_in->value = "Couldn't finish signing in with Google: " + waited.error;
        break;
      case GoogleLoopback::End::kAnswered:
        switch (waited.callback.kind) {
          case claktory::GoogleCallback::Kind::kDeclined:
            sign_in->error = "cancelled";
            break;
          case claktory::GoogleCallback::Kind::kCode: {
            claktory::GoogleTokenAnswer token =
                Exchange(sign_in->request, waited.callback.value);
            ::SecureZeroMemory(waited.callback.value.data(),
                               waited.callback.value.size());
            if (!token.ok) sign_in->error = "failed";
            sign_in->value = std::move(token.value);
            break;
          }
          default:
            sign_in->error = "failed";
            sign_in->value = waited.callback.value;
            break;
        }
        break;
    }
    ::PostMessageW(window, kGoogleSignInDoneMessage, sign_in->id, 0);
  }).detach();
}

void GoogleChannel::Done(WPARAM sign_in) {
  if (!current_ || current_->id != sign_in) return;
  std::shared_ptr<SignIn> done = std::move(current_);
  auto result = std::move(pending_);
  if (result) {
    if (done->error.empty()) {
      result->Success(EncodableValue(done->value));
    } else {
      result->Error(done->error, done->value);
    }
  }
  ::SecureZeroMemory(done->value.data(), done->value.size());
  // The person is in the browser's tab: back to the window that asked.
  if (::IsIconic(window_)) ::ShowWindow(window_, SW_RESTORE);
  ::SetForegroundWindow(window_);
}
