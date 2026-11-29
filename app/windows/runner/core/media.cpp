#include "core/media.h"

#include <cctype>
#include <cstddef>

namespace claktory {

namespace {

constexpr std::size_t kPathMaxLength = 32767;

bool IsSeparator(char c) { return c == '\\' || c == '/'; }

std::string Lower(const std::string& text) {
  std::string lower = text;
  for (auto& c : lower) {
    c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
  }
  return lower;
}

}  // namespace

bool IsVideoToOpen(const std::string& path) {
  if (path.size() < 4 || path.size() > kPathMaxLength) return false;
  if (!std::isalpha(static_cast<unsigned char>(path[0])) || path[1] != ':' ||
      !IsSeparator(path[2])) {
    return false;
  }
  for (std::size_t i = 0; i < path.size(); ++i) {
    unsigned char c = static_cast<unsigned char>(path[i]);
    if (c < 0x20 || c == 0x7f) return false;
    if (i > 1 && path[i] == ':') return false;
  }
  std::size_t name = path.find_last_of("\\/");
  std::size_t dot = path.find_last_of('.');
  if (dot == std::string::npos || dot < name || dot + 1 == path.size()) {
    return false;
  }
  std::string extension = Lower(path.substr(dot + 1));
  return extension == "mp4" || extension == "m4v" || extension == "mov";
}

}  // namespace claktory
