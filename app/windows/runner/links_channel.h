#ifndef RUNNER_LINKS_CHANNEL_H_
#define RUNNER_LINKS_CHANNEL_H_

#include <flutter/binary_messenger.h>
#include <flutter/encodable_value.h>
#include <flutter/method_channel.h>
#include <windows.h>

#include <memory>
#include <string>
#include <vector>

// factory/links on Windows (lib/links.dart; the Mac's AppDelegate.swift):
// the links that opened the app, claktory://add?code=… or a pairing code.
// The installer registers the flavor's scheme (claktory, claktory-dev,
// claktory-debug) with the launcher as its open command, so a link clicked
// anywhere starts the app with it as an argument. When the app is already
// running, that new start hands its links to this window in a WM_COPYDATA
// (SendLinks) and leaves.
//
// The app asks "listen" once its window can take them: it's given those
// that came before, then each as it comes ("opened").
class LinksChannel {
 public:
  LinksChannel(flutter::BinaryMessenger* messenger,
               std::vector<std::string> waiting);

  // The window got a WM_COPYDATA: true when it was links, taken.
  bool OnCopyData(const COPYDATASTRUCT& data);

 private:
  void Opened(const std::string& link);

  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> channel_;
  std::vector<std::string> waiting_;
  bool listening_ = false;
};

// Hands [links] to the app's window already open, [window]; false when it
// didn't take them.
bool SendLinks(HWND window, const std::vector<std::string>& links);

#endif  // RUNNER_LINKS_CHANNEL_H_
