#ifndef RUNNER_ORG_IDENTITY_FILES_H_
#define RUNNER_ORG_IDENTITY_FILES_H_

#include <optional>
#include <string>

// Where this PC keeps the organizations it joined (app/lib/org/
// identities.dart): each its own device key, pass and places, as opaque bytes
// by name, the Mac's and the iPhone's OrgIdentities.swift's counterpart.
//
// Each entry is a file of its own in the app's folder (app_paths.h),
// org\<name>.dpapi: a short header, then what CryptProtectData made of it
// with user DPAPI and the entry's own entropy (core/org_identities.h). Only
// this Windows account on this PC opens it; the folder is local, never
// roaming, so it never follows the person to another PC, and a file copied
// to another entry's name doesn't open there. As with the connections
// (file_store.h), any program running as this account could open it too.
namespace org_identity_files {

struct Got {
  // kUnreadable: there, but not one this account can open (damaged, another
  // account's, or another entry's); it won't open by trying again.
  enum class Status { kFound, kMissing, kUnreadable, kFailed };
  Status status = Status::kMissing;
  std::string data;
  std::string error;
};

Got Get(const std::string& name);

// The error's words, or nullopt once it's kept.
std::optional<std::string> Put(const std::string& name,
                               const std::string& data);

// Nothing there is no failure.
std::optional<std::string> Delete(const std::string& name);

}  // namespace org_identity_files

#endif  // RUNNER_ORG_IDENTITY_FILES_H_
