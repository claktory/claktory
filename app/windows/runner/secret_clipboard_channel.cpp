#include "secret_clipboard_channel.h"

#include <flutter/standard_method_codec.h>

#include <cstdint>
#include <optional>
#include <string>

#include "secret_clipboard.h"

using flutter::EncodableMap;
using flutter::EncodableValue;

namespace {

const EncodableValue* Field(const EncodableValue* arguments, const char* name) {
  const auto* map = arguments ? std::get_if<EncodableMap>(arguments) : nullptr;
  if (map == nullptr) return nullptr;
  auto found = map->find(EncodableValue(name));
  return found == map->end() ? nullptr : &found->second;
}

std::optional<int64_t> Integer(const EncodableValue* value) {
  if (value == nullptr) return std::nullopt;
  if (const auto* narrow = std::get_if<int32_t>(value)) return *narrow;
  if (const auto* wide = std::get_if<int64_t>(value)) return *wide;
  return std::nullopt;
}

}  // namespace

SecretClipboardChannel::SecretClipboardChannel(
    flutter::BinaryMessenger* messenger, HWND window)
    : channel_(std::make_unique<flutter::MethodChannel<EncodableValue>>(
          messenger, "factory/secret-clipboard",
          &flutter::StandardMethodCodec::GetInstance())),
      window_(window) {
  channel_->SetMethodCallHandler([this](const auto& call, auto result) {
    const std::string& method = call.method_name();
    const EncodableValue* arguments = call.arguments();
    if (method == "copy") {
      const auto* text = Field(arguments, "text");
      const std::string* words = text ? std::get_if<std::string>(text) : nullptr;
      std::optional<int64_t> seconds = Integer(Field(arguments, "seconds"));
      if (words == nullptr || !seconds || *seconds <= 0) {
        result->Error("failed", "copy needs its text and how long it works");
        return;
      }
      std::string error;
      std::optional<int64_t> token =
          secret_clipboard::Copy(window_, *words, *seconds, &error);
      if (!token) {
        result->Error("failed", error);
        return;
      }
      result->Success(EncodableValue(*token));
      return;
    }
    if (method == "clear") {
      std::optional<int64_t> token = Integer(Field(arguments, "token"));
      if (token) secret_clipboard::Clear(window_, *token);
      result->Success();
      return;
    }
    if (method == "sweep") {
      secret_clipboard::Sweep(window_);
      result->Success();
      return;
    }
    result->NotImplemented();
  });
}

SecretClipboardChannel::~SecretClipboardChannel() {
  channel_->SetMethodCallHandler(nullptr);
}
