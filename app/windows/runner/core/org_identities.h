#ifndef RUNNER_CORE_ORG_IDENTITIES_H_
#define RUNNER_CORE_ORG_IDENTITIES_H_

// The rules for the organizations this PC joined (org_identities_channel.h),
// apart from Windows itself, so the tests build them anywhere: the same
// names and sizes as the Mac's and the iPhone's OrgIdentities.swift.

#include <cstddef>
#include <string>

namespace claktory {

// The most an entry holds: an identity is a key, a pass and its places.
constexpr size_t kOrgIdentityLimit = 4096;

// An entry's name: 1 to 32 of a-z, 0-9, _ and - (identities.dart names them
// org-<hash>, and its list "index"), so it's always a plain file name.
bool IsOrgIdentityName(const std::string& name);

// DPAPI's entropy for the entry [name]: a file copied to another entry's
// name, or a blob sealed for anything else, doesn't open as it.
std::string OrgIdentityEntropy(const std::string& name);

}  // namespace claktory

#endif  // RUNNER_CORE_ORG_IDENTITIES_H_
