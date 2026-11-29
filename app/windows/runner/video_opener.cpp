#include "video_opener.h"

#include <windows.h>
#include <shellapi.h>

#include "core/media.h"
#include "utils.h"

bool IsVideoFileToOpen(const std::string& path) {
  if (!claktory::IsVideoToOpen(path)) return false;
  std::wstring wide = Utf16FromUtf8(path);
  if (wide.empty()) return false;
  DWORD attributes = ::GetFileAttributesW(wide.c_str());
  return attributes != INVALID_FILE_ATTRIBUTES &&
         (attributes & (FILE_ATTRIBUTE_DIRECTORY |
                        FILE_ATTRIBUTE_REPARSE_POINT)) == 0;
}

bool OpenVideoElsewhere(const std::string& path) {
  if (!IsVideoFileToOpen(path)) return false;
  std::wstring wide = Utf16FromUtf8(path);
  SHELLEXECUTEINFOW info = {};
  info.cbSize = sizeof(info);
  info.fMask = SEE_MASK_NOASYNC;
  info.lpVerb = L"open";
  info.lpFile = wide.c_str();
  info.nShow = SW_SHOWNORMAL;
  return ::ShellExecuteExW(&info) != FALSE;
}
