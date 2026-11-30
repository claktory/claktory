#include "window_channel.h"

#include <flutter/standard_method_codec.h>

#include <cmath>
#include <optional>
#include <string>
#include <variant>
#include <vector>

#include "drop_target.h"
#include "file_dialogs.h"
#include "utils.h"

using flutter::EncodableList;
using flutter::EncodableMap;
using flutter::EncodableValue;

namespace {

// The most a caption button's side may be, in physical pixels: anything
// larger isn't one.
constexpr double kMaxSide = 4096;

// [left, top, right, bottom], numbers, a sensible rectangle.
std::optional<claktory::Rect> RectFrom(const EncodableMap& map,
                                       const char* name) {
  auto found = map.find(EncodableValue(name));
  if (found == map.end()) return std::nullopt;
  const auto* list = std::get_if<EncodableList>(&found->second);
  if (list == nullptr || list->size() != 4) return std::nullopt;
  double side[4];
  for (size_t i = 0; i < 4; ++i) {
    const EncodableValue& value = (*list)[i];
    if (const auto* number = std::get_if<double>(&value)) {
      side[i] = *number;
    } else if (const auto* whole = std::get_if<int32_t>(&value)) {
      side[i] = *whole;
    } else {
      return std::nullopt;
    }
    if (!std::isfinite(side[i]) || std::fabs(side[i]) > 100000) {
      return std::nullopt;
    }
  }
  if (side[2] <= side[0] || side[3] <= side[1] ||
      side[2] - side[0] > kMaxSide || side[3] - side[1] > kMaxSide) {
    return std::nullopt;
  }
  return claktory::Rect{static_cast<int>(std::lround(side[0])),
                        static_cast<int>(std::lround(side[1])),
                        static_cast<int>(std::lround(side[2])),
                        static_cast<int>(std::lround(side[3]))};
}

std::optional<claktory::CaptionButtons> ButtonsFrom(
    const EncodableValue* arguments) {
  if (arguments == nullptr) return std::nullopt;
  const auto* map = std::get_if<EncodableMap>(arguments);
  if (map == nullptr) return std::nullopt;
  auto minimize = RectFrom(*map, "minimize");
  auto maximize = RectFrom(*map, "maximize");
  auto close = RectFrom(*map, "close");
  if (!minimize || !maximize || !close) return std::nullopt;
  return claktory::CaptionButtons{*minimize, *maximize, *close};
}

EncodableValue NameOf(std::optional<claktory::CaptionButton> button) {
  if (!button) return EncodableValue();
  switch (*button) {
    case claktory::CaptionButton::kMinimize:
      return EncodableValue("minimize");
    case claktory::CaptionButton::kMaximize:
      return EncodableValue("maximize");
    case claktory::CaptionButton::kClose:
      return EncodableValue("close");
  }
  return EncodableValue();
}

}  // namespace

WindowChannel::WindowChannel(flutter::BinaryMessenger* messenger,
                             Win32Window* frame, HWND view)
    : channel_(std::make_unique<flutter::MethodChannel<EncodableValue>>(
          messenger, "factory/window",
          &flutter::StandardMethodCodec::GetInstance())),
      caption_channel_(std::make_unique<flutter::MethodChannel<EncodableValue>>(
          messenger, "factory/window/caption",
          &flutter::StandardMethodCodec::GetInstance())),
      frame_(frame),
      window_(frame->GetHandle()),
      view_(view) {
  channel_->SetMethodCallHandler(
      [this](const auto& call, auto result) { Handle(call, std::move(result)); });
  caption_channel_->SetMethodCallHandler([this](const auto& call, auto result) {
    HandleCaption(call, std::move(result));
  });

  auto* channel = channel_.get();
  drop_target_ = new DropTarget(
      view_,
      [channel](int count) {
        channel->InvokeMethod("filesOver",
                              std::make_unique<EncodableValue>(count));
      },
      [channel](std::vector<std::string> paths) {
        EncodableList list;
        for (auto& path : paths) list.emplace_back(std::move(path));
        channel->InvokeMethod("filesDropped",
                              std::make_unique<EncodableValue>(std::move(list)));
      });
  drop_target_->Register();
}

WindowChannel::~WindowChannel() {
  if (drop_target_ != nullptr) {
    drop_target_->Revoke();
    drop_target_->Release();
    drop_target_ = nullptr;
  }
}

void WindowChannel::Handle(
    const flutter::MethodCall<EncodableValue>& call,
    std::unique_ptr<flutter::MethodResult<EncodableValue>> result) {
  const std::string& method = call.method_name();
  const EncodableValue* arguments = call.arguments();

  if (method == "drag") {
    result->Success();
    Drag();
    return;
  }
  if (method == "zoom") {
    result->Success();
    ToggleMaximized();
    return;
  }
  if (method == "band") {
    if (arguments != nullptr) {
      if (const auto* height = std::get_if<double>(arguments)) {
        if (*height > 0) band_height_ = *height;
      }
    }
    result->Success();
    return;
  }
  if (method == "devMark") {
    result->Success();
    return;
  }
  if (method == "pickFolder") {
    std::string from;
    if (arguments != nullptr) {
      if (const auto* text = std::get_if<std::string>(arguments)) from = *text;
    }
    std::optional<std::string> folder = PickFolder(window_, from);
    if (folder) {
      result->Success(EncodableValue(*folder));
    } else {
      result->Success();
    }
    return;
  }
  if (method == "pickFiles") {
    EncodableList paths;
    for (auto& path : PickFiles(window_)) paths.emplace_back(std::move(path));
    result->Success(EncodableValue(std::move(paths)));
    return;
  }
  if (method == "takeFiles") {
    bool takes = false;
    if (arguments != nullptr) {
      if (const auto* value = std::get_if<bool>(arguments)) takes = *value;
    }
    if (drop_target_ != nullptr) drop_target_->set_takes_files(takes);
    result->Success();
    return;
  }
  result->NotImplemented();
}

void WindowChannel::Drag() {
  // The app asks once the pointer has moved with the button down; a late
  // request after the button came up would put the window in keyboard move
  // mode, so it's dropped.
  int button = ::GetSystemMetrics(SM_SWAPBUTTON) ? VK_RBUTTON : VK_LBUTTON;
  if ((::GetAsyncKeyState(button) & 0x8000) == 0) return;
  POINT pressed{};
  ::GetCursorPos(&pressed);
  ::ReleaseCapture();
  // As if the title bar itself were pressed: Windows' own move, with Snap,
  // and a maximized window restored under the pointer once it moves. It
  // returns once the button is released.
  ::SendMessageW(window_, WM_NCLBUTTONDOWN, HTCAPTION,
                 MAKELPARAM(pressed.x, pressed.y));
  // The move swallowed the button's release, so Flutter is told of it;
  // otherwise it would take the next click for the rest of a drag.
  POINT at{};
  ::GetCursorPos(&at);
  ::ScreenToClient(view_, &at);
  ::PostMessageW(view_, WM_LBUTTONUP, 0, MAKELPARAM(at.x, at.y));
}

void WindowChannel::HandleCaption(
    const flutter::MethodCall<EncodableValue>& call,
    std::unique_ptr<flutter::MethodResult<EncodableValue>> result) {
  const std::string& method = call.method_name();
  if (method == "titleBar") {
    result->Success(
        EncodableValue(frame_->integrated() ? "integrated" : "system"));
    return;
  }
  if (method == "buttons") {
    if (frame_->integrated()) {
      std::optional<claktory::CaptionButtons> buttons =
          ButtonsFrom(call.arguments());
      // Once per change: whether the window answers for the buttons now.
      Log(buttons ? "caption buttons placed"
          : call.arguments() == nullptr || call.arguments()->IsNull()
              ? "caption buttons gone"
              : "caption buttons refused: not three rectangles");
      frame_->SetCaptionButtons(buttons);
    }
    result->Success();
    return;
  }
  if (method == "systemMenu") {
    // [x, y]: where in the view, in its physical pixels.
    const auto* at = std::get_if<EncodableList>(call.arguments());
    POINT point{};
    bool read = at != nullptr && at->size() == 2;
    for (size_t i = 0; read && i < 2; ++i) {
      const auto* number = std::get_if<double>(&(*at)[i]);
      read = number != nullptr && std::isfinite(*number) &&
             std::fabs(*number) <= 100000;
      if (read) {
        (i == 0 ? point.x : point.y) = static_cast<LONG>(std::lround(*number));
      }
    }
    result->Success();
    Log(read ? "window menu asked for" : "window menu refused: not [x, y]");
    if (read && frame_->integrated()) {
      ::ClientToScreen(view_, &point);
      frame_->ShowSystemMenu(point);
    }
    return;
  }
  if (method == "minimize" || method == "close") {
    result->Success();
    // Pressed by a screen reader or the keyboard, not the pointer.
    Log("caption button pressed from the app: " + method);
    frame_->PressCaptionButton(method == "minimize"
                                   ? claktory::CaptionButton::kMinimize
                                   : claktory::CaptionButton::kClose);
    return;
  }
  result->NotImplemented();
}

void WindowChannel::CaptionChanged() {
  EncodableMap state{
      {EncodableValue("hovered"), NameOf(frame_->hovered_caption_button())},
      {EncodableValue("pressed"), NameOf(frame_->pressed_caption_button())},
      {EncodableValue("maximized"), EncodableValue(frame_->maximized())},
      {EncodableValue("active"), EncodableValue(frame_->active())},
  };
  caption_channel_->InvokeMethod("caption",
                         std::make_unique<EncodableValue>(std::move(state)));
}

void WindowChannel::ToggleMaximized() {
  ::ShowWindow(window_, ::IsZoomed(window_) ? SW_RESTORE : SW_MAXIMIZE);
}
