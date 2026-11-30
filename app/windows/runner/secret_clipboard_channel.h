#ifndef RUNNER_SECRET_CLIPBOARD_CHANNEL_H_
#define RUNNER_SECRET_CLIPBOARD_CHANNEL_H_

#include <windows.h>

#include <flutter/binary_messenger.h>
#include <flutter/encodable_value.h>
#include <flutter/method_channel.h>

#include <memory>

// factory/secret-clipboard on Windows (lib/people/secret_clipboard.dart),
// over secret_clipboard.h:
// - "copy" {text, seconds} → the copy's token (a random number in its own
//   mark), or a "failed" error;
// - "clear" {token} → null: empties the clipboard if that copy is still on
//   it; token -1 only says the channel is here;
// - "sweep" → null: empties it if one of this app's copies there is past its
//   time.
class SecretClipboardChannel {
 public:
  SecretClipboardChannel(flutter::BinaryMessenger* messenger, HWND window);
  ~SecretClipboardChannel();

 private:
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> channel_;
  HWND window_;
};

#endif  // RUNNER_SECRET_CLIPBOARD_CHANNEL_H_
