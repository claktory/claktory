#include "core/links.h"

#include <cctype>

namespace claktory {

namespace {

const char* const kSchemes[] = {"claktory", "claktory-dev", "claktory-debug",
                                "factory"};

bool SameIgnoringCase(const std::string& text, const char* word) {
  std::size_t i = 0;
  for (; word[i] != '\0'; ++i) {
    if (i >= text.size()) return false;
    if (std::tolower(static_cast<unsigned char>(text[i])) != word[i]) {
      return false;
    }
  }
  return i == text.size();
}

}  // namespace

bool IsAppLink(const std::string& argument) {
  if (argument.empty() || argument.size() > kLinkMaxLength) return false;
  for (char c : argument) {
    if (c < 0x21 || c > 0x7e) return false;
  }
  std::size_t colon = argument.find(':');
  if (colon == std::string::npos) return false;
  std::string scheme = argument.substr(0, colon);
  for (const char* known : kSchemes) {
    if (SameIgnoringCase(scheme, known)) return true;
  }
  return false;
}

std::vector<std::string> AppLinks(const std::vector<std::string>& arguments) {
  std::vector<std::string> links;
  for (const auto& argument : arguments) {
    if (IsAppLink(argument)) links.push_back(argument);
  }
  return links;
}

std::vector<std::string> NonLinkArguments(
    const std::vector<std::string>& arguments) {
  std::vector<std::string> rest;
  for (const auto& argument : arguments) {
    if (IsAppLink(argument)) return {};
    rest.push_back(argument);
  }
  return rest;
}

}  // namespace claktory
