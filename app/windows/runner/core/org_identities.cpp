#include "core/org_identities.h"

namespace claktory {

bool IsOrgIdentityName(const std::string& name) {
  if (name.empty() || name.size() > 32) return false;
  for (char c : name) {
    bool allowed = (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') ||
                   c == '_' || c == '-';
    if (!allowed) return false;
  }
  return true;
}

std::string OrgIdentityEntropy(const std::string& name) {
  return "Claktory organization identity v1\n" + name;
}

}  // namespace claktory
