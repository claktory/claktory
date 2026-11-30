#include "secret_clipboard.h"

#include <chrono>
#include <cstring>
#include <random>
#include <thread>

#include "flavor.h"
#include "utils.h"

namespace secret_clipboard {
namespace {

// Another program may hold the clipboard for a moment; a person copying
// doesn't notice a short wait for it.
constexpr int kOpenTries = 10;
constexpr auto kOpenWait = std::chrono::milliseconds(20);

// Windows' own formats saying what may be done with a copy: a DWORD 0 for
// "not in history" and "not to the cloud", anything at all for "monitors
// leave it be".
constexpr wchar_t kNoHistory[] = L"CanIncludeInClipboardHistory";
constexpr wchar_t kNoCloud[] = L"CanUploadToCloudClipboard";
constexpr wchar_t kNoMonitors[] = L"ExcludeClipboardContentFromMonitorProcessing";

// This flavor's own mark on a copy: when it stops working, in Unix
// seconds, then the copy's token.
struct Mark {
  int64_t expiry;
  int64_t token;
};

UINT MarkFormat() {
  static const UINT format = ::RegisterClipboardFormatW(
      (std::wstring(flavor::kAppId) + L".secret-mark").c_str());
  return format;
}

int64_t Now() {
  return std::chrono::duration_cast<std::chrono::seconds>(
             std::chrono::system_clock::now().time_since_epoch())
      .count();
}

bool Open(HWND owner) {
  for (int tries = 0; tries < kOpenTries; ++tries) {
    if (::OpenClipboard(owner)) return true;
    std::this_thread::sleep_for(kOpenWait);
  }
  return false;
}

// Puts [size] bytes of [data] on the open clipboard as [format].
bool Put(UINT format, const void* data, size_t size) {
  if (format == 0) return false;
  HGLOBAL memory = ::GlobalAlloc(GMEM_MOVEABLE, size);
  if (memory == nullptr) return false;
  void* at = ::GlobalLock(memory);
  if (at == nullptr) {
    ::GlobalFree(memory);
    return false;
  }
  std::memcpy(at, data, size);
  ::GlobalUnlock(memory);
  if (::SetClipboardData(format, memory) == nullptr) {
    ::GlobalFree(memory);
    return false;
  }
  return true;
}

bool PutDword(const wchar_t* name, DWORD value) {
  return Put(::RegisterClipboardFormatW(name), &value, sizeof value);
}

// The open clipboard's mark, if it holds one of this flavor's copies.
std::optional<Mark> ReadMark() {
  HANDLE memory = ::GetClipboardData(MarkFormat());
  if (memory == nullptr || ::GlobalSize(memory) < sizeof(Mark)) {
    return std::nullopt;
  }
  const void* at = ::GlobalLock(memory);
  if (at == nullptr) return std::nullopt;
  Mark mark{};
  std::memcpy(&mark, at, sizeof mark);
  ::GlobalUnlock(memory);
  return mark;
}

// A token no other copy has: 62 random bits, never negative.
int64_t NewToken() {
  std::random_device random;
  uint64_t high = random();
  uint64_t low = random();
  return static_cast<int64_t>(((high << 32) | low) >> 2);
}

}  // namespace

std::optional<int64_t> Copy(HWND owner, const std::string& text,
                            int64_t seconds, std::string* error) {
  std::wstring wide = Utf16FromUtf8(text);
  if (wide.empty() != text.empty()) {
    *error = "the text isn't UTF-8";
    return std::nullopt;
  }
  if (!Open(owner)) {
    *error = "the clipboard is busy: " + Win32ErrorMessage(::GetLastError());
    return std::nullopt;
  }
  // Without every mark, nothing at all is left on the clipboard: never the
  // text unmarked.
  Mark mark{Now() + seconds, NewToken()};
  bool kept = ::EmptyClipboard() && PutDword(kNoHistory, 0) &&
              PutDword(kNoCloud, 0) && PutDword(kNoMonitors, 0) &&
              Put(MarkFormat(), &mark, sizeof mark) &&
              Put(CF_UNICODETEXT, wide.c_str(),
                  (wide.size() + 1) * sizeof(wchar_t));
  DWORD failure = kept ? 0 : ::GetLastError();
  if (!kept) ::EmptyClipboard();
  ::CloseClipboard();
  if (!kept) {
    *error = "couldn't copy: " + Win32ErrorMessage(failure);
    return std::nullopt;
  }
  return mark.token;
}

void Clear(HWND owner, int64_t token) {
  if (token < 0 || !::IsClipboardFormatAvailable(MarkFormat())) return;
  if (!Open(owner)) return;
  // Anything copied since took the mark with it.
  std::optional<Mark> mark = ReadMark();
  if (mark && mark->token == token) ::EmptyClipboard();
  ::CloseClipboard();
}

void Sweep(HWND owner) {
  if (!::IsClipboardFormatAvailable(MarkFormat())) return;
  if (!Open(owner)) return;
  std::optional<Mark> mark = ReadMark();
  if (mark && Now() >= mark->expiry) ::EmptyClipboard();
  ::CloseClipboard();
}

}  // namespace secret_clipboard
