// What the runner keeps on disk, checked on Windows itself: the app's
// private folder (owner, protected DACL, junctions and loose DACLs refused or
// tightened), user DPAPI round trips, the connection store's rules over the
// real DpapiFile, the plain JSON files, and which files Open in another app
// hands to the default player. A console program with no
// window, so it runs over ssh as the account under test.
//
// It works in the debug flavor's folder (%LOCALAPPDATA%\Claktory\app-debug):
// it removes that folder first and last, so run it where no debug build's
// connections matter. Each part runs in a process of its own (the app finds
// its folder once per process), the program starting itself for each.
//
// DPAPI needs the account's own sign-in: over ssh with a key, Windows has no
// password to open the account's master key with, and CryptProtectData
// answers "Access is denied". The store's part then says SKIPPED (exit 2)
// rather than failing; run it in the account's desktop session for those.
//
// The secret clipboard's part (secret_clipboard.h) copies, clears and
// sweeps on this sign-in's own clipboard, overwriting what's there.
//
// The library search's part (library_search.h) leaves copies of a System32
// library, under names of its own, in a folder it makes current, in a folder
// on PATH and beside this exe, and removes them after.
//
// It also checks the organizations' entries (org_identity_files.h) over
// real DPAPI, and the listener Google's answer comes back to
// (google_loopback.h): strays refused while it waits, this sign-in's answer
// taken, then nothing listening. "windows_smoke org-shape" only lists what
// the organizations' entries a debug build kept hold, by field name.
//
// Built by app/windows/tool/cross_build.sh on a Mac (beside the app).
// winsock2.h before windows.h, whose older winsock.h it replaces.
#include <winsock2.h>
#include <windows.h>
#include <aclapi.h>
#include <sddl.h>
#include <shlobj.h>

#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <memory>
#include <iterator>
#include <optional>
#include <string>
#include <thread>
#include <vector>

#include "app_paths.h"
#include "core/connection_store.h"
#include "core/google_auth.h"
#include "core/json.h"
#include "file_store.h"
#include "flavor.h"
#include "library_search.h"
#include "secret_clipboard.h"
#include "google_loopback.h"
#include "org_identity_files.h"
#include "utils.h"
#include "video_opener.h"

using claktory::ConnectionStore;
using claktory::Json;

namespace {

int checks = 0;
int failures = 0;

void Check(bool condition, const char* what) {
  ++checks;
  if (!condition) {
    ++failures;
    std::printf("FAIL: %s\n", what);
  } else {
    std::printf("ok: %s\n", what);
  }
}

std::wstring ClaktoryFolder() {
  PWSTR local = nullptr;
  std::wstring folder;
  if (SUCCEEDED(::SHGetKnownFolderPath(FOLDERID_LocalAppData, 0, nullptr,
                                       &local))) {
    folder = std::wstring(local) + L"\\Claktory";
  }
  ::CoTaskMemFree(local);
  return folder;
}

std::wstring TestFolder() {
  return ClaktoryFolder() + L"\\" + flavor::kDataFolder;
}

// Removes [folder] and what's in it (a junction itself, never its target).
void RemoveTree(const std::wstring& folder) {
  DWORD attributes = ::GetFileAttributesW(folder.c_str());
  if (attributes == INVALID_FILE_ATTRIBUTES) return;
  if (attributes & FILE_ATTRIBUTE_REPARSE_POINT) {
    ::RemoveDirectoryW(folder.c_str());
    return;
  }
  WIN32_FIND_DATAW found;
  HANDLE find = ::FindFirstFileW((folder + L"\\*").c_str(), &found);
  if (find != INVALID_HANDLE_VALUE) {
    do {
      std::wstring name = found.cFileName;
      if (name == L"." || name == L"..") continue;
      std::wstring path = folder + L"\\" + name;
      if (found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) {
        RemoveTree(path);
      } else {
        ::SetFileAttributesW(path.c_str(), FILE_ATTRIBUTE_NORMAL);
        ::DeleteFileW(path.c_str());
      }
    } while (::FindNextFileW(find, &found));
    ::FindClose(find);
  }
  ::RemoveDirectoryW(folder.c_str());
}

// [path]'s owner and DACL as SDDL ("O:...D:..."), empty when unreadable.
std::wstring Sddl(const std::wstring& path) {
  PSECURITY_DESCRIPTOR descriptor = nullptr;
  if (::GetNamedSecurityInfoW(path.c_str(), SE_FILE_OBJECT,
                              OWNER_SECURITY_INFORMATION |
                                  DACL_SECURITY_INFORMATION,
                              nullptr, nullptr, nullptr, nullptr,
                              &descriptor) != ERROR_SUCCESS) {
    return std::wstring();
  }
  LPWSTR text = nullptr;
  std::wstring sddl;
  if (::ConvertSecurityDescriptorToStringSecurityDescriptorW(
          descriptor, SDDL_REVISION_1,
          OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &text,
          nullptr)) {
    sddl = text;
    ::LocalFree(text);
  }
  // SetNamedSecurityInfo marks a DACL it sets auto-inherited (AI), which
  // changes no one's access: compared without it.
  size_t mark = sddl.find(L"D:PAI");
  if (mark != std::wstring::npos) sddl.erase(mark + 3, 2);
  ::LocalFree(descriptor);
  return sddl;
}

std::wstring UserSid() {
  HANDLE token = nullptr;
  std::wstring sid;
  if (!::OpenProcessToken(::GetCurrentProcess(), TOKEN_QUERY, &token)) {
    return sid;
  }
  BYTE buffer[256];
  DWORD size = 0;
  if (::GetTokenInformation(token, TokenUser, buffer, sizeof(buffer), &size)) {
    LPWSTR text = nullptr;
    if (::ConvertSidToStringSidW(reinterpret_cast<TOKEN_USER*>(buffer)->User.Sid,
                                 &text)) {
      sid = text;
      ::LocalFree(text);
    }
  }
  ::CloseHandle(token);
  return sid;
}

// Runs [command] with no window; its exit code, or -1.
int Run(std::wstring command) {
  STARTUPINFOW startup{};
  startup.cb = sizeof(startup);
  PROCESS_INFORMATION process{};
  if (!::CreateProcessW(nullptr, command.data(), nullptr, nullptr, TRUE, 0,
                        nullptr, nullptr, &startup, &process)) {
    return -1;
  }
  ::WaitForSingleObject(process.hProcess, 60000);
  DWORD code = static_cast<DWORD>(-1);
  ::GetExitCodeProcess(process.hProcess, &code);
  ::CloseHandle(process.hProcess);
  ::CloseHandle(process.hThread);
  return static_cast<int>(code);
}

void Print(const char* label, const std::wstring& text) {
  std::printf("  %s %s\n", label, Utf8FromUtf16(text.c_str()).c_str());
}

std::wstring WantedSddl() {
  std::wstring user = UserSid();
  return L"O:" + user + L"D:P(A;OICI;FA;;;" + user + L")(A;OICI;FA;;;SY)";
}

void FolderNew() {
  std::wstring folder = TestFolder();
  RemoveTree(folder);
  auto made = AppDataFolder();
  Check(made.has_value() && *made == folder, "a new folder is made");
  std::wstring sddl = Sddl(folder);
  Print("new folder:", sddl);
  Check(sddl == WantedSddl(),
        "a new folder: owned by the user, only user and SYSTEM");
}

// One already there with what LocalAppData passes down (Administrators
// too): taken, and made private again.
void FolderExisting() {
  std::wstring folder = TestFolder();
  RemoveTree(folder);
  ::CreateDirectoryW(folder.c_str(), nullptr);
  Print("inherited:", Sddl(folder));
  auto taken = AppDataFolder();
  std::wstring sddl = Sddl(folder);
  Print("taken:", sddl);
  Check(taken.has_value(), "an existing plain folder is used");
  Check(sddl == WantedSddl(), "an existing folder's DACL is made private");
}

// A junction in its place (to another folder of the user's, say) is refused.
void FolderJunction() {
  std::wstring folder = TestFolder();
  RemoveTree(folder);
  std::wstring elsewhere = ClaktoryFolder() + L"\\smoke-elsewhere";
  RemoveTree(elsewhere);
  ::CreateDirectoryW(elsewhere.c_str(), nullptr);
  std::wstring command = L"cmd.exe /c mklink /J \"" + folder + L"\" \"" +
                         elsewhere + L"\" >nul";
  bool linked = Run(command) == 0;
  Check(linked, "(setup) a junction made in the folder's place");
  if (linked) {
    Check(!AppDataFolder().has_value(), "a junction in its place is refused");
    Check(!AppDataFile(L"connections.dpapi").has_value(),
          "so no file is kept through it");
    WIN32_FIND_DATAW found;
    HANDLE inside = ::FindFirstFileW((elsewhere + L"\\*.dpapi").c_str(), &found);
    Check(inside == INVALID_HANDLE_VALUE, "and nothing lands at its target");
    if (inside != INVALID_HANDLE_VALUE) ::FindClose(inside);
  }
  RemoveTree(folder);
  RemoveTree(elsewhere);
}

// Exit code for a part that couldn't run here.
constexpr int kSkipped = 2;
bool skipped = false;

void StoreChecks() {
  RemoveTree(TestFolder());
  std::string logged;
  auto log = [&logged](const std::string& line) { logged += line + "\n"; };

  {
    ConnectionStore store(std::make_unique<DpapiFile>(L"connections.dpapi"),
                          log);
    Json connections = Json::MakeMap(
        {{"ws://127.0.0.1:7420", Json::String("secret-token-smoke-check")}});
    auto refused = store.Write(connections);
    Check(refused.has_value() && refused->code == "credentials_read_failed",
          "no write before the first read");
    auto first = store.Read();
    Check(std::holds_alternative<Json>(first) &&
              std::get<Json>(first).is_map() &&
              std::get<Json>(first).map().empty(),
          "nothing kept reads as no connections");
    // Whether DPAPI works in this sign-in at all, asked of DPAPI itself.
    DATA_BLOB plain{5, reinterpret_cast<BYTE*>(const_cast<char*>("probe"))};
    DATA_BLOB sealed{};
    if (!::CryptProtectData(&plain, nullptr, nullptr, nullptr, nullptr,
                            CRYPTPROTECT_UI_FORBIDDEN, &sealed)) {
      std::printf(
          "SKIPPED: DPAPI isn't open in this sign-in (%s); run the store's "
          "part in the account's desktop session\n",
          Win32ErrorMessage(::GetLastError()).c_str());
      auto failed = store.Write(connections);
      Check(failed.has_value() && failed->code == "credentials_write_failed",
            "a write DPAPI refuses fails as credentials_write_failed");
      skipped = true;
      return;
    }
    ::LocalFree(sealed.pbData);
    Check(!store.Write(connections).has_value(), "then it's kept");
    auto again = store.Read();
    Check(std::holds_alternative<Json>(again) &&
              std::get<Json>(again) == connections,
          "and reads back the same (DPAPI round trip)");
  }

  auto path = AppDataFile(L"connections.dpapi");
  Check(path.has_value(), "the store's file has a path");
  if (!path) return;
  FileRead raw = ReadWholeFile(*path);
  Check(raw.status == FileRead::Status::kFound, "the file is there");
  if (raw.data.size() < 32) return;
  Check(raw.data.rfind("CLAKTORY-DPAPI-1\n", 0) == 0, "with its header");
  Check(raw.data.find("secret-token-smoke-check") == std::string::npos &&
            raw.data.find("127.0.0.1") == std::string::npos,
        "and no plain text in it");
  std::wstring sddl = Sddl(*path);
  Print("file:", sddl);
  Check(sddl.find(L"BA") == std::string::npos &&
            sddl.find(L"BU") == std::string::npos &&
            sddl.find(L"AU") == std::string::npos,
        "the file inherits the private DACL (no Administrators or Users)");
  WIN32_FIND_DATAW found;
  HANDLE copies = ::FindFirstFileW((*path + L".*.new").c_str(), &found);
  Check(copies == INVALID_HANDLE_VALUE, "no copy left beside it");
  if (copies != INVALID_HANDLE_VALUE) ::FindClose(copies);

  // A damaged blob: unreadable, and never written over.
  std::string damaged = raw.data;
  damaged[damaged.size() / 2] ^= 0x5A;
  WriteWholeFile(*path, damaged);
  {
    ConnectionStore store(std::make_unique<DpapiFile>(L"connections.dpapi"),
                          log);
    auto read = store.Read();
    Check(std::holds_alternative<claktory::StoreFailure>(read) &&
              std::get<claktory::StoreFailure>(read).code ==
                  "credentials_unreadable",
          "a damaged blob reads as unreadable");
    auto refused = store.Write(Json::MakeMap());
    Check(refused.has_value() && refused->code == "credentials_read_failed",
          "and isn't written over");
    Check(ReadWholeFile(*path).data == damaged, "it's left as it was");
    Check(!store.Reset().has_value(), "starting over removes it");
    Check(ReadWholeFile(*path).status == FileRead::Status::kMissing,
          "it's gone");
    Check(!store.Write(Json::MakeMap({{"a", Json::String("b")}})).has_value(),
          "and writing works again");
  }

  // Not a blob of ours at all.
  WriteWholeFile(*path, "not dpapi");
  {
    ConnectionStore store(std::make_unique<DpapiFile>(L"connections.dpapi"),
                          log);
    auto read = store.Read();
    Check(std::holds_alternative<claktory::StoreFailure>(read) &&
              std::get<claktory::StoreFailure>(read).code ==
                  "credentials_unreadable",
          "a file without the header reads as unreadable");
  }
  std::printf("  store log:\n%s", logged.c_str());
}

void JsonFileChecks() {
  JsonFile drafts(L"drafts.json");
  Json value = Json::MakeMap({{"agent", Json::String("half a message")}});
  Check(!drafts.Write(value).has_value(), "drafts are kept");
  auto back = drafts.Read();
  Check(back.has_value() && *back == value, "and read back");
}

// Which files Open in another app hands to the default player
// (video_opener.cpp): a video file that's there, never a folder or a link
// named like a video.
void VideoFiles() {
  std::wstring folder = TestFolder() + L"\\smoke-videos";
  RemoveTree(TestFolder());
  ::CreateDirectoryW(TestFolder().c_str(), nullptr);
  ::CreateDirectoryW(folder.c_str(), nullptr);
  auto make = [](const std::wstring& path) {
    HANDLE file = ::CreateFileW(path.c_str(), GENERIC_WRITE, 0, nullptr,
                                CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file != INVALID_HANDLE_VALUE) ::CloseHandle(file);
  };
  std::string base = Utf8FromUtf16(folder.c_str());
  make(folder + L"\\clip.mp4");
  make(folder + L"\\run.bat");
  ::CreateDirectoryW((folder + L"\\folder.mp4").c_str(), nullptr);
  Check(IsVideoFileToOpen(base + "\\clip.mp4"), "a video file is opened");
  Check(!IsVideoFileToOpen(base + "\\missing.mp4"),
        "a video that isn't there isn't");
  Check(!IsVideoFileToOpen(base + "\\folder.mp4"),
        "nor a folder named like one");
  Check(!IsVideoFileToOpen(base + "\\run.bat"), "nor a program");
  bool linked = ::CreateSymbolicLinkW(
                    (folder + L"\\link.mp4").c_str(),
                    (folder + L"\\run.bat").c_str(),
                    SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE) != FALSE;
  if (linked) {
    Check(!IsVideoFileToOpen(base + "\\link.mp4"),
          "nor a link named like a video, to a program");
  } else {
    std::printf("SKIPPED: this account can't make a symlink (Developer Mode "
                "off): the link row\n");
    skipped = true;
  }
  RemoveTree(TestFolder());
}

// The text on the clipboard now, or nullopt when it holds none.
std::optional<std::wstring> ClipboardText(HWND owner) {
  if (!::OpenClipboard(owner)) return std::nullopt;
  std::optional<std::wstring> text;
  if (HANDLE memory = ::GetClipboardData(CF_UNICODETEXT)) {
    if (const auto* at = static_cast<const wchar_t*>(::GlobalLock(memory))) {
      text = std::wstring(at);
      ::GlobalUnlock(memory);
    }
  }
  ::CloseClipboard();
  return text;
}

// The DWORD on the clipboard as Windows' format [name], if any.
std::optional<DWORD> ClipboardDword(HWND owner, const wchar_t* name) {
  if (!::OpenClipboard(owner)) return std::nullopt;
  std::optional<DWORD> value;
  HANDLE memory = ::GetClipboardData(::RegisterClipboardFormatW(name));
  if (memory != nullptr && ::GlobalSize(memory) >= sizeof(DWORD)) {
    if (const auto* at = static_cast<const DWORD*>(::GlobalLock(memory))) {
      value = *at;
      ::GlobalUnlock(memory);
    }
  }
  ::CloseClipboard();
  return value;
}

// Puts [text] on the clipboard as another program would, unmarked.
void CopyPlain(HWND owner, const std::wstring& text) {
  if (!::OpenClipboard(owner)) return;
  ::EmptyClipboard();
  size_t size = (text.size() + 1) * sizeof(wchar_t);
  HGLOBAL memory = ::GlobalAlloc(GMEM_MOVEABLE, size);
  if (memory != nullptr) {
    std::memcpy(::GlobalLock(memory), text.c_str(), size);
    ::GlobalUnlock(memory);
    if (::SetClipboardData(CF_UNICODETEXT, memory) == nullptr) {
      ::GlobalFree(memory);
    }
  }
  ::CloseClipboard();
}

void SecretClipboardChecks() {
  HWND owner = ::CreateWindowExW(0, L"STATIC", L"", 0, 0, 0, 0, 0,
                                 HWND_MESSAGE, nullptr, nullptr, nullptr);
  std::string error;
  std::optional<int64_t> token =
      secret_clipboard::Copy(owner, "ABCD-1234", 600, &error);
  if (!token) {
    std::printf("SKIPPED: no clipboard in this sign-in (%s); run this part "
                "in the account's desktop session\n",
                error.c_str());
    skipped = true;
    ::DestroyWindow(owner);
    return;
  }
  Check(ClipboardText(owner) == L"ABCD-1234", "a code is copied as text");
  Check(ClipboardDword(owner, L"CanIncludeInClipboardHistory") == 0u,
        "kept out of the clipboard's history");
  Check(ClipboardDword(owner, L"CanUploadToCloudClipboard") == 0u,
        "and out of the cloud clipboard");
  secret_clipboard::Sweep(owner);
  Check(ClipboardText(owner) == L"ABCD-1234",
        "a sweep leaves a copy that still works");
  secret_clipboard::Clear(owner, -1);
  Check(ClipboardText(owner) == L"ABCD-1234",
        "asking whether the channel is here clears nothing");
  secret_clipboard::Clear(owner, *token);
  Check(!ClipboardText(owner), "clearing it empties the clipboard");

  token = secret_clipboard::Copy(owner, "ABCD-1234", 600, &error);
  CopyPlain(owner, L"something the person copied");
  if (token) secret_clipboard::Clear(owner, *token);
  Check(ClipboardText(owner) == L"something the person copied",
        "what the person copied since is left");
  secret_clipboard::Sweep(owner);
  Check(ClipboardText(owner) == L"something the person copied",
        "a sweep leaves what isn't this app's");

  secret_clipboard::Copy(owner, "ABCD-1234", -1, &error);
  secret_clipboard::Sweep(owner);
  Check(!ClipboardText(owner), "a sweep clears this app's copy past its time");
  ::DestroyWindow(owner);
}

// A copy of a small System32 library at [path].
bool PlantLibrary(const std::wstring& path) {
  wchar_t system[MAX_PATH];
  UINT length = ::GetSystemDirectoryW(system, MAX_PATH);
  if (length == 0 || length >= MAX_PATH) return false;
  return ::CopyFileW((std::wstring(system) + L"\\version.dll").c_str(),
                     path.c_str(), FALSE) != FALSE;
}

bool Loads(const wchar_t* name) {
  HMODULE module = ::LoadLibraryW(name);
  if (module == nullptr) return false;
  ::FreeLibrary(module);
  return true;
}

void LibrarySearchChecks() {
  wchar_t self[MAX_PATH * 4];
  DWORD length = ::GetModuleFileNameW(nullptr, self,
                                      static_cast<DWORD>(std::size(self)));
  std::wstring exe_folder(self, length);
  exe_folder.resize(exe_folder.find_last_of(L'\\'));
  wchar_t temp[MAX_PATH];
  ::GetTempPathW(MAX_PATH, temp);
  std::wstring base = std::wstring(temp) + L"claktory-library-search";
  RemoveTree(base);
  std::wstring current = base + L"\\current";
  std::wstring on_path = base + L"\\on-path";
  ::CreateDirectoryW(base.c_str(), nullptr);
  ::CreateDirectoryW(current.c_str(), nullptr);
  ::CreateDirectoryW(on_path.c_str(), nullptr);
  std::wstring beside = exe_folder + L"\\claktory_beside.dll";
  bool planted = PlantLibrary(current + L"\\claktory_current.dll") &&
                 PlantLibrary(on_path + L"\\claktory_on_path.dll") &&
                 PlantLibrary(beside);
  Check(planted, "the libraries are planted");
  wchar_t path[32767];
  DWORD path_length = ::GetEnvironmentVariableW(L"PATH", path, 32767);
  std::wstring new_path =
      on_path + L";" + std::wstring(path, path_length < 32767 ? path_length : 0);
  ::SetEnvironmentVariableW(L"PATH", new_path.c_str());
  ::SetCurrentDirectoryW(current.c_str());

  // Without the limit, Windows would load both planted ones.
  Check(Loads(L"claktory_current.dll"),
        "before: a library in the current folder loads by name");
  Check(Loads(L"claktory_on_path.dll"),
        "before: a library in a folder on PATH loads by name");

  Check(LimitLibrarySearch(), "the search is limited");
  Check(!Loads(L"claktory_current.dll"),
        "a library in the current folder no longer loads by name");
  Check(!Loads(L"claktory_on_path.dll"),
        "nor one in a folder on PATH");
  Check(Loads(L"claktory_beside.dll"),
        "a library beside the exe still loads by name");
  Check(Loads(L"version.dll"), "and one in System32");
  // The app's Rust library, which Dart loads by name, with what it needs.
  if (::GetFileAttributesW((exe_folder + L"\\claktory_tunnel.dll").c_str()) !=
      INVALID_FILE_ATTRIBUTES) {
    Check(Loads(L"claktory_tunnel.dll"), "the app's Rust library still loads");
  } else {
    std::printf("no claktory_tunnel.dll beside this exe: not tried\n");
  }

  ::SetCurrentDirectoryW(exe_folder.c_str());
  ::DeleteFileW(beside.c_str());
  RemoveTree(base);
// The organizations' entries (org_identity_files.h): names that are plain
// file names only, nothing kept in plain text, and a file copied to another
// entry's name doesn't open there.
void OrgIdentityFiles() {
  namespace files = org_identity_files;
  using Status = files::Got::Status;
  RemoveTree(TestFolder());
  Check(files::Put("..\\connections", "x").has_value(),
        "a name that isn't an entry's is refused");
  Check(files::Get("Index").status == Status::kFailed,
        "and isn't read either");
  Check(files::Put("org-big", std::string(4097, 'x')).has_value(),
        "more than 4096 bytes is refused");
  Check(files::Get("org-none").status == Status::kMissing,
        "an entry never kept reads as missing");
  Check(!files::Delete("org-none").has_value(),
        "and deleting it is no failure");
  const std::string identity =
      R"({"kind":"org","device_key":"smoke-private-half-1234567890"})";
  if (std::optional<std::string> refused = files::Put("org-a", identity)) {
    std::printf("SKIPPED: DPAPI isn't open in this sign-in (%s); run this "
                "part in the account's desktop session\n",
                refused->c_str());
    skipped = true;
    RemoveTree(TestFolder());
    return;
  }
  files::Got got = files::Get("org-a");
  Check(got.status == Status::kFound && got.data == identity,
        "an entry reads back the same (DPAPI round trip)");
  std::wstring folder = TestFolder() + L"\\org";
  FileRead raw = ReadWholeFile(folder + L"\\org-a.dpapi");
  Check(raw.status == FileRead::Status::kFound &&
            raw.data.find("smoke-private-half") == std::string::npos,
        "nothing of it is on disk in plain text");
  ::CopyFileW((folder + L"\\org-a.dpapi").c_str(),
              (folder + L"\\org-b.dpapi").c_str(), FALSE);
  Check(files::Get("org-b").status == Status::kUnreadable,
        "a file copied to another entry's name doesn't open there");
  Check(!files::Put("org-a", "{}").has_value() &&
            files::Get("org-a").data == "{}",
        "a new value takes the old one's place");
  Check(!files::Delete("org-a").has_value() &&
            files::Get("org-a").status == Status::kMissing,
        "a deleted entry is gone");
  RemoveTree(TestFolder());
}

// What each organization entry in the debug app's folder holds after a
// real join, without changing anything: its name, its size on disk and
// decoded, and the names of its top-level fields, never their values. Only
// by name ("org-shape"), never in the full run, which empties the folder.
void OrgShape() {
  namespace files = org_identity_files;
  std::wstring folder = TestFolder() + L"\\org";
  WIN32_FIND_DATAW found;
  HANDLE find = ::FindFirstFileW((folder + L"\\*.dpapi").c_str(), &found);
  if (find == INVALID_HANDLE_VALUE) {
    std::printf("no entries in %s\n", Utf8FromUtf16(folder.c_str()).c_str());
    return;
  }
  do {
    std::wstring file = found.cFileName;
    std::string name =
        Utf8FromUtf16(file.substr(0, file.size() - 6).c_str());
    uint64_t on_disk =
        (uint64_t{found.nFileSizeHigh} << 32) | found.nFileSizeLow;
    std::printf("%s: %llu bytes on disk", name.c_str(),
                static_cast<unsigned long long>(on_disk));
    files::Got got = files::Get(name);
    if (got.status != files::Got::Status::kFound) {
      std::printf(", doesn't open here (%s)\n", got.error.c_str());
      skipped = true;
      continue;
    }
    std::printf(", %zu bytes decoded", got.data.size());
    std::optional<Json> json = claktory::ReadJson(got.data);
    if (!json) {
      std::printf(", not JSON\n");
    } else if (json->is_map()) {
      std::printf(", fields:");
      for (const auto& [key, value] : json->map()) {
        std::printf(" %s", key.c_str());
      }
      std::printf("\n");
    } else if (json->is_list()) {
      std::printf(", a list of %zu\n", json->list().size());
    } else {
      std::printf(", a single value\n");
    }
  } while (::FindNextFileW(find, &found));
  ::FindClose(find);
}

// Connects to 127.0.0.1:[port], sends [request] and reads the answer to its
// end; "" when it can't connect.
std::string Ask(uint16_t port, const std::string& request) {
  SOCKET client = ::socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
  if (client == INVALID_SOCKET) return std::string();
  sockaddr_in address{};
  address.sin_family = AF_INET;
  address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  address.sin_port = htons(port);
  if (::connect(client, reinterpret_cast<const sockaddr*>(&address),
                sizeof(address)) == SOCKET_ERROR) {
    ::closesocket(client);
    return std::string();
  }
  ::send(client, request.data(), static_cast<int>(request.size()), 0);
  std::string answer;
  char buffer[1024];
  int got = 0;
  while ((got = ::recv(client, buffer, sizeof(buffer), 0)) > 0) {
    answer.append(buffer, static_cast<size_t>(got));
  }
  ::closesocket(client);
  return answer;
}

std::optional<claktory::GoogleAuthRequest> LoopbackRequest(uint16_t port) {
  return claktory::GoogleAuthRequest::Make(
      "smoke.apps.googleusercontent.com", claktory::kGoogleAuthorize,
      claktory::kGoogleToken, "bm9uY2U", "", "", std::vector<uint8_t>(32, 1),
      std::vector<uint8_t>(32, 2), port, false);
}

// The listener for Google's answer (google_loopback.h).
void GoogleLoopbackChecks() {
  using End = GoogleLoopback::End;
  using std::chrono::milliseconds;
  WSADATA data{};
  ::WSAStartup(MAKEWORD(2, 2), &data);
  std::string error;
  {
    std::unique_ptr<GoogleLoopback> loopback = GoogleLoopback::Open(&error);
    Check(loopback != nullptr && loopback->port() != 0,
          "it listens on a port the system picked");
    if (!loopback) return;
    uint16_t port = loopback->port();
    std::optional<claktory::GoogleAuthRequest> request = LoopbackRequest(port);
    std::atomic<bool> cancelled{false};
    GoogleLoopback::Waited waited;
    std::thread waiting([&]() {
      waited = loopback->Wait(*request, cancelled, milliseconds(20000));
    });
    std::string stray = Ask(port, "GET /favicon.ico HTTP/1.1\r\nHost: x\r\n\r\n");
    Check(stray.rfind("HTTP/1.1 400 ", 0) == 0, "a stray request gets a 400");
    std::string wrong = Ask(port,
                            "GET /oauth2redirect?code=stolen&state=guess "
                            "HTTP/1.1\r\nHost: x\r\n\r\n");
    Check(wrong.rfind("HTTP/1.1 400 ", 0) == 0,
          "so does one with another state, and the wait goes on");
    std::string right = Ask(port, "GET /oauth2redirect?code=4%2Fabc&state=" +
                                      request->state +
                                      " HTTP/1.1\r\nHost: x\r\n\r\n");
    waiting.join();
    Check(right.find("You can go back to Claktory.") != std::string::npos &&
              right.find("4/abc") == std::string::npos,
          "this sign-in's answer gets the page, which shows nothing of it");
    Check(waited.end == End::kAnswered &&
              waited.callback.kind == claktory::GoogleCallback::Kind::kCode &&
              waited.callback.value == "4/abc",
          "and its code is taken");
    Check(Ask(port, "GET / HTTP/1.1\r\n\r\n").empty(),
          "then nothing listens there");
  }
  {
    std::unique_ptr<GoogleLoopback> loopback = GoogleLoopback::Open(&error);
    if (!loopback) return;
    std::optional<claktory::GoogleAuthRequest> request =
        LoopbackRequest(loopback->port());
    std::atomic<bool> cancelled{false};
    GoogleLoopback::Waited waited;
    std::thread waiting([&]() {
      waited = loopback->Wait(*request, cancelled, milliseconds(20000));
    });
    for (int i = 0; i < GoogleLoopback::kMostRequests; ++i) {
      Ask(loopback->port(), "GET /x HTTP/1.1\r\n\r\n");
    }
    waiting.join();
    Check(waited.end == End::kTooMany, "twenty strays end the wait");
  }
  {
    std::unique_ptr<GoogleLoopback> loopback = GoogleLoopback::Open(&error);
    if (!loopback) return;
    std::optional<claktory::GoogleAuthRequest> request =
        LoopbackRequest(loopback->port());
    std::atomic<bool> cancelled{false};
    auto started = std::chrono::steady_clock::now();
    std::thread cancel([&]() {
      std::this_thread::sleep_for(milliseconds(300));
      cancelled = true;
    });
    GoogleLoopback::Waited waited =
        loopback->Wait(*request, cancelled, milliseconds(20000));
    cancel.join();
    Check(waited.end == End::kCancelled &&
              std::chrono::steady_clock::now() - started < milliseconds(3000),
          "Cancel ends the wait at once");
    GoogleLoopback::Waited late =
        GoogleLoopback::Open(&error)->Wait(*request, cancelled,
                                           milliseconds(20000));
    Check(late.end == End::kCancelled, "and a cancelled one never starts");
  }
  {
    std::unique_ptr<GoogleLoopback> loopback = GoogleLoopback::Open(&error);
    if (!loopback) return;
    std::optional<claktory::GoogleAuthRequest> request =
        LoopbackRequest(loopback->port());
    std::atomic<bool> cancelled{false};
    Check(loopback->Wait(*request, cancelled, milliseconds(500)).end ==
              End::kTimedOut,
          "and it ends when the time's up");
  }
  ::WSACleanup();
}

struct Part {
  const char* name;
  void (*run)();
};

constexpr Part kParts[] = {
    {"folder-new", FolderNew},
    {"folder-existing", FolderExisting},
    {"folder-junction", FolderJunction},
    {"store", StoreChecks},
    {"json", JsonFileChecks},
    {"video-files", VideoFiles},
    {"secret-clipboard", SecretClipboardChecks},
    {"library-search", LibrarySearchChecks},
    {"org-identities", OrgIdentityFiles},
    {"google-loopback", GoogleLoopbackChecks},
};

}  // namespace

int wmain(int argc, wchar_t** argv) {
  ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
  if (argc > 1) {
    std::string wanted = Utf8FromUtf16(argv[1]);
    if (wanted == "org-shape") {
      OrgShape();
      return skipped ? kSkipped : 0;
    }
    for (const Part& part : kParts) {
      if (wanted != part.name) continue;
      std::printf("== %s\n", part.name);
      part.run();
      std::printf("%d checks, %d failed\n", checks, failures);
      std::fflush(stdout);
      return failures > 0 ? 1 : skipped ? kSkipped : 0;
    }
    std::printf("no part %s\n", wanted.c_str());
    return 1;
  }
  std::printf("flavor folder: %s\n",
              Utf8FromUtf16(TestFolder().c_str()).c_str());
  std::fflush(stdout);
  wchar_t self[MAX_PATH * 4];
  DWORD length = ::GetModuleFileNameW(nullptr, self,
                                      static_cast<DWORD>(std::size(self)));
  int failed = 0;
  int skipped_parts = 0;
  for (const Part& part : kParts) {
    std::wstring command = L"\"" + std::wstring(self, length) + L"\" " +
                           Utf16FromUtf8(part.name);
    int code = Run(command);
    if (code == kSkipped) {
      ++skipped_parts;
    } else if (code != 0) {
      ++failed;
      std::printf("PART FAILED: %s (%d)\n", part.name, code);
    }
  }
  RemoveTree(TestFolder());
  std::printf("%d parts: %d failed, %d skipped\n",
              static_cast<int>(std::size(kParts)), failed, skipped_parts);
  ::CoUninitialize();
  return failed > 0 ? 1 : 0;
}
