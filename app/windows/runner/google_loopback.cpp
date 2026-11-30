// winsock2.h before anything that brings windows.h, whose older winsock.h
// it replaces.
#include <winsock2.h>
#include <ws2tcpip.h>

#include "google_loopback.h"

#include <windows.h>

#include "utils.h"

namespace {

// The most of a request's head read: Google's answer is one line of a few
// hundred bytes.
constexpr size_t kMostHead = 8192;

// How long one connection may take to say what it wants.
constexpr DWORD kRequestTimeoutMs = 3000;

SOCKET AsSocket(uintptr_t socket) { return static_cast<SOCKET>(socket); }

std::string ReadHead(SOCKET client) {
  std::string head;
  char buffer[1024];
  while (head.size() < kMostHead && head.find("\r\n\r\n") == std::string::npos) {
    int got = ::recv(client, buffer, static_cast<int>(sizeof(buffer)), 0);
    if (got <= 0) break;
    head.append(buffer, static_cast<size_t>(got));
  }
  return head;
}

void SendAll(SOCKET client, const std::string& text) {
  size_t done = 0;
  while (done < text.size()) {
    int sent = ::send(client, text.data() + done,
                      static_cast<int>(text.size() - done), 0);
    if (sent <= 0) return;
    done += static_cast<size_t>(sent);
  }
}

void Hang(SOCKET client) {
  ::shutdown(client, SD_SEND);
  ::closesocket(client);
}

}  // namespace

std::unique_ptr<GoogleLoopback> GoogleLoopback::Open(std::string* error) {
  std::unique_ptr<GoogleLoopback> loopback(new GoogleLoopback());
  WSADATA data{};
  if (::WSAStartup(MAKEWORD(2, 2), &data) != 0) {
    *error = "Couldn't finish signing in with Google: Windows' network didn't start.";
    return nullptr;
  }
  loopback->started_ = true;
  SOCKET listener = ::socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
  if (listener == INVALID_SOCKET) {
    *error = "Couldn't finish signing in with Google: " +
             Win32ErrorMessage(static_cast<DWORD>(::WSAGetLastError()));
    return nullptr;
  }
  loopback->listener_ = static_cast<uintptr_t>(listener);
  // No other program may take this port while it's listened on.
  BOOL exclusive = TRUE;
  ::setsockopt(listener, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
               reinterpret_cast<const char*>(&exclusive), sizeof(exclusive));
  sockaddr_in address{};
  address.sin_family = AF_INET;
  address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  address.sin_port = 0;
  int length = static_cast<int>(sizeof(address));
  if (::bind(listener, reinterpret_cast<const sockaddr*>(&address), length) ==
          SOCKET_ERROR ||
      ::listen(listener, 4) == SOCKET_ERROR ||
      ::getsockname(listener, reinterpret_cast<sockaddr*>(&address), &length) ==
          SOCKET_ERROR) {
    *error = "Couldn't finish signing in with Google: " +
             Win32ErrorMessage(static_cast<DWORD>(::WSAGetLastError()));
    return nullptr;
  }
  loopback->port_ = ntohs(address.sin_port);
  return loopback;
}

GoogleLoopback::~GoogleLoopback() {
  Close();
  if (started_) ::WSACleanup();
}

void GoogleLoopback::Close() {
  if (AsSocket(listener_) != INVALID_SOCKET) {
    ::closesocket(AsSocket(listener_));
    listener_ = static_cast<uintptr_t>(INVALID_SOCKET);
  }
}

GoogleLoopback::Waited GoogleLoopback::Wait(
    const claktory::GoogleAuthRequest& request,
    const std::atomic<bool>& cancelled, std::chrono::milliseconds most) {
  using Clock = std::chrono::steady_clock;
  const Clock::time_point deadline = Clock::now() + most;
  Waited waited;
  int requests = 0;
  while (true) {
    if (AsSocket(listener_) == INVALID_SOCKET) {
      waited.end = End::kFailed;
      waited.error = "Nothing listens for Google's answer.";
      return waited;
    }
    if (cancelled.load()) {
      Close();
      waited.end = End::kCancelled;
      return waited;
    }
    if (Clock::now() >= deadline) {
      Close();
      waited.end = End::kTimedOut;
      return waited;
    }
    fd_set ready;
    FD_ZERO(&ready);
    FD_SET(AsSocket(listener_), &ready);
    timeval tick{0, 200 * 1000};
    int count = ::select(0, &ready, nullptr, nullptr, &tick);
    if (count == SOCKET_ERROR) {
      waited.error = Win32ErrorMessage(static_cast<DWORD>(::WSAGetLastError()));
      Close();
      waited.end = End::kFailed;
      return waited;
    }
    if (count == 0) continue;
    SOCKET client = ::accept(AsSocket(listener_), nullptr, nullptr);
    if (client == INVALID_SOCKET) continue;
    DWORD timeout = kRequestTimeoutMs;
    ::setsockopt(client, SOL_SOCKET, SO_RCVTIMEO,
                 reinterpret_cast<const char*>(&timeout), sizeof(timeout));
    ::setsockopt(client, SOL_SOCKET, SO_SNDTIMEO,
                 reinterpret_cast<const char*>(&timeout), sizeof(timeout));
    std::string head = ReadHead(client);
    claktory::GoogleCallback callback =
        claktory::ReadGoogleCallback(request, head);
    ::SecureZeroMemory(head.data(), head.size());
    if (callback.kind == claktory::GoogleCallback::Kind::kStray) {
      SendAll(client, claktory::GoogleStrayPage());
      Hang(client);
      if (++requests >= kMostRequests) {
        Close();
        waited.end = End::kTooMany;
        return waited;
      }
      continue;
    }
    SendAll(client, claktory::GoogleAnswerPage());
    Hang(client);
    Close();
    waited.end = End::kAnswered;
    waited.callback = std::move(callback);
    return waited;
  }
}
