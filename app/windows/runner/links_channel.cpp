#include "links_channel.h"

#include <flutter/standard_method_codec.h>

#include <utility>

#include "core/links.h"
#include "utils.h"

using flutter::EncodableList;
using flutter::EncodableValue;

namespace {

// What marks a WM_COPYDATA as a link, one per message: "CLNK".
constexpr ULONG_PTR kLinkData = 0x434C4E4B;

// How long a new start waits for the open window to take a link.
constexpr UINT kSendTimeoutMs = 5000;

}  // namespace

LinksChannel::LinksChannel(flutter::BinaryMessenger* messenger,
                           std::vector<std::string> waiting)
    : waiting_(std::move(waiting)) {
  channel_ = std::make_unique<flutter::MethodChannel<EncodableValue>>(
      messenger, "factory/links",
      &flutter::StandardMethodCodec::GetInstance());
  channel_->SetMethodCallHandler(
      [this](const flutter::MethodCall<EncodableValue>& call,
             std::unique_ptr<flutter::MethodResult<EncodableValue>> result) {
        if (call.method_name() != "listen") {
          result->NotImplemented();
          return;
        }
        listening_ = true;
        EncodableList links;
        for (auto& link : waiting_) links.emplace_back(std::move(link));
        waiting_.clear();
        result->Success(EncodableValue(std::move(links)));
      });
}

bool LinksChannel::OnCopyData(const COPYDATASTRUCT& data) {
  if (data.dwData != kLinkData) return false;
  if (data.lpData == nullptr || data.cbData > claktory::kLinkMaxLength) {
    return true;
  }
  std::string link(static_cast<const char*>(data.lpData), data.cbData);
  if (claktory::IsAppLink(link)) Opened(link);
  return true;
}

void LinksChannel::Opened(const std::string& link) {
  Log("a link opened the app");
  if (!listening_) {
    waiting_.push_back(link);
    return;
  }
  channel_->InvokeMethod("opened", std::make_unique<EncodableValue>(link));
}

bool SendLinks(HWND window, const std::vector<std::string>& links) {
  for (const auto& link : links) {
    COPYDATASTRUCT data{};
    data.dwData = kLinkData;
    data.cbData = static_cast<DWORD>(link.size());
    data.lpData = const_cast<char*>(link.data());
    DWORD_PTR answer = 0;
    if (::SendMessageTimeoutW(window, WM_COPYDATA, 0,
                              reinterpret_cast<LPARAM>(&data),
                              SMTO_ABORTIFHUNG | SMTO_BLOCK, kSendTimeoutMs,
                              &answer) == 0 ||
        answer == 0) {
      return false;
    }
  }
  return true;
}
