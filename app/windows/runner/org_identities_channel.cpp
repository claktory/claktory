#include "org_identities_channel.h"

#include <flutter/standard_method_codec.h>
#include <windows.h>

#include <cstdint>
#include <optional>
#include <string>
#include <utility>
#include <variant>
#include <vector>

#include "org_identity_files.h"

using flutter::EncodableMap;
using flutter::EncodableValue;

namespace {

const std::string* Text(const EncodableMap& arguments, const char* key) {
  auto found = arguments.find(EncodableValue(key));
  if (found == arguments.end()) return nullptr;
  return std::get_if<std::string>(&found->second);
}

}  // namespace

OrgIdentitiesChannel::OrgIdentitiesChannel(flutter::BinaryMessenger* messenger) {
  channel_ = std::make_unique<flutter::MethodChannel<EncodableValue>>(
      messenger, "factory/org-identities",
      &flutter::StandardMethodCodec::GetInstance());
  channel_->SetMethodCallHandler([](const auto& call, auto result) {
    const auto* arguments = std::get_if<EncodableMap>(call.arguments());
    const std::string* name =
        arguments == nullptr ? nullptr : Text(*arguments, "name");
    if (name == nullptr) {
      result->Error("failed", "No entry's name.");
      return;
    }
    const std::string& method = call.method_name();
    if (method == "get") {
      org_identity_files::Got got = org_identity_files::Get(*name);
      switch (got.status) {
        case org_identity_files::Got::Status::kFound: {
          std::vector<uint8_t> bytes(got.data.begin(), got.data.end());
          ::SecureZeroMemory(got.data.data(), got.data.size());
          result->Success(EncodableValue(std::move(bytes)));
          return;
        }
        case org_identity_files::Got::Status::kMissing:
          result->Success();
          return;
        case org_identity_files::Got::Status::kUnreadable:
          result->Error("unreadable", got.error);
          return;
        case org_identity_files::Got::Status::kFailed:
          result->Error("failed", got.error);
          return;
      }
    }
    if (method == "put") {
      auto found = arguments->find(EncodableValue("bytes"));
      const auto* bytes = found == arguments->end()
                              ? nullptr
                              : std::get_if<std::vector<uint8_t>>(&found->second);
      if (bytes == nullptr) {
        result->Error("failed", "No bytes.");
        return;
      }
      std::string data(bytes->begin(), bytes->end());
      std::optional<std::string> error = org_identity_files::Put(*name, data);
      ::SecureZeroMemory(data.data(), data.size());
      if (error) {
        result->Error("failed", *error);
      } else {
        result->Success();
      }
      return;
    }
    if (method == "delete") {
      if (std::optional<std::string> error = org_identity_files::Delete(*name)) {
        result->Error("failed", *error);
      } else {
        result->Success();
      }
      return;
    }
    result->NotImplemented();
  });
}

OrgIdentitiesChannel::~OrgIdentitiesChannel() {
  channel_->SetMethodCallHandler(nullptr);
}
