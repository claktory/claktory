#ifndef RUNNER_GOOGLE_LOOPBACK_H_
#define RUNNER_GOOGLE_LOOPBACK_H_

#include <atomic>
#include <chrono>
#include <cstdint>
#include <memory>
#include <string>

#include "core/google_auth.h"

// Where Google's answer comes back to this PC (google_channel.h): a listener
// on 127.0.0.1 only, never another address, on a port the system picks.
// Any program on this PC can reach it, so a request that isn't this
// sign-in's answer (core/google_auth.h's kStray) gets a plain 400 and the
// wait goes on, for at most kMostRequests requests and the time given.
// Closed once it's answered, cancelled or out of time.
class GoogleLoopback {
 public:
  static constexpr int kMostRequests = 20;

  // Listening, or nullptr with [error] saying why.
  static std::unique_ptr<GoogleLoopback> Open(std::string* error);
  ~GoogleLoopback();

  uint16_t port() const { return port_; }

  enum class End { kAnswered, kCancelled, kTimedOut, kTooMany, kFailed };
  struct Waited {
    End end = End::kFailed;
    // With kAnswered: this sign-in's answer (a code, declined or failed).
    claktory::GoogleCallback callback;
    std::string error;
  };

  // Waits for [request]'s answer, until [cancelled] or [most] has passed;
  // the browser's tab then gets a page saying only to go back to Claktory.
  Waited Wait(const claktory::GoogleAuthRequest& request,
              const std::atomic<bool>& cancelled,
              std::chrono::milliseconds most);

 private:
  GoogleLoopback() = default;
  void Close();

  // A SOCKET; INVALID_SOCKET (all ones) once closed.
  uintptr_t listener_ = ~uintptr_t{0};
  uint16_t port_ = 0;
  bool started_ = false;
};

#endif  // RUNNER_GOOGLE_LOOPBACK_H_
