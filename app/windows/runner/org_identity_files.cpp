#include "org_identity_files.h"

#include <windows.h>

#include <utility>

#include "app_paths.h"
#include "core/org_identities.h"
#include "file_store.h"
#include "utils.h"

namespace org_identity_files {
namespace {

// The start of each entry's file, then the DPAPI blob.
constexpr char kHeader[] = "CLAKTORY-ORG-1\n";
constexpr size_t kHeaderSize = sizeof(kHeader) - 1;

// The app's folder's org\, made if missing: in it, it takes the folder's
// private DACL. One that's there but isn't a plain folder (a junction, a
// link, a file) isn't used.
std::optional<std::wstring> Folder(std::string* error) {
  std::optional<std::wstring> app = AppDataFolder();
  if (!app) {
    *error = "Claktory's folder for this app is missing.";
    return std::nullopt;
  }
  std::wstring folder = *app + L"\\org";
  DWORD attributes = ::GetFileAttributesW(folder.c_str());
  if (attributes == INVALID_FILE_ATTRIBUTES) {
    if (!::CreateDirectoryW(folder.c_str(), nullptr) &&
        ::GetLastError() != ERROR_ALREADY_EXISTS) {
      *error = "The organizations' folder couldn't be made: " +
               Win32ErrorMessage(::GetLastError());
      return std::nullopt;
    }
    attributes = ::GetFileAttributesW(folder.c_str());
  }
  if (attributes == INVALID_FILE_ATTRIBUTES ||
      !(attributes & FILE_ATTRIBUTE_DIRECTORY) ||
      (attributes & FILE_ATTRIBUTE_REPARSE_POINT)) {
    *error = "The organizations' folder isn't a plain folder, so it isn't used.";
    return std::nullopt;
  }
  return folder;
}

std::optional<std::wstring> File(const std::string& name, std::string* error) {
  if (!claktory::IsOrgIdentityName(name)) {
    *error = "Not an entry's name.";
    return std::nullopt;
  }
  std::optional<std::wstring> folder = Folder(error);
  if (!folder) return std::nullopt;
  return *folder + L"\\" + Utf16FromUtf8(name) + L".dpapi";
}

}  // namespace

Got Get(const std::string& name) {
  Got got;
  std::optional<std::wstring> path = File(name, &got.error);
  if (!path) {
    got.status = Got::Status::kFailed;
    return got;
  }
  FileRead kept = ReadWholeFile(*path);
  switch (kept.status) {
    case FileRead::Status::kMissing:
      got.status = Got::Status::kMissing;
      return got;
    case FileRead::Status::kFailed:
      got.status = Got::Status::kFailed;
      got.error = kept.error;
      return got;
    case FileRead::Status::kFound:
      break;
  }
  if (kept.data.size() <= kHeaderSize ||
      kept.data.compare(0, kHeaderSize, kHeader) != 0) {
    got.status = Got::Status::kUnreadable;
    got.error = "The file isn't an organization's.";
    return got;
  }
  DpapiOpened opened = OpenWithDpapi(kept.data.substr(kHeaderSize),
                                     claktory::OrgIdentityEntropy(name));
  switch (opened.status) {
    case DpapiOpened::Status::kOpened:
      got.status = Got::Status::kFound;
      got.data = std::move(opened.data);
      return got;
    case DpapiOpened::Status::kNotThisOne:
      got.status = Got::Status::kUnreadable;
      break;
    case DpapiOpened::Status::kUnavailable:
      got.status = Got::Status::kFailed;
      break;
  }
  got.error = "Windows couldn't open it: " + opened.error;
  return got;
}

std::optional<std::string> Put(const std::string& name,
                               const std::string& data) {
  if (data.size() > claktory::kOrgIdentityLimit) {
    return "More than " + std::to_string(claktory::kOrgIdentityLimit) +
           " bytes.";
  }
  std::string error;
  std::optional<std::wstring> path = File(name, &error);
  if (!path) return error;
  std::string sealed;
  if (std::optional<std::string> refused =
          SealWithDpapi(data, claktory::OrgIdentityEntropy(name),
                        L"Claktory organization", &sealed)) {
    return "Windows couldn't protect it: " + *refused;
  }
  std::string file(kHeader, kHeaderSize);
  file += sealed;
  return WriteWholeFile(*path, file);
}

std::optional<std::string> Delete(const std::string& name) {
  std::string error;
  std::optional<std::wstring> path = File(name, &error);
  if (!path) return error;
  return DeleteFileIfThere(*path);
}

}  // namespace org_identity_files
