#ifndef RUNNER_CORE_LINKS_H_
#define RUNNER_CORE_LINKS_H_

#include <cstddef>
#include <string>
#include <vector>

namespace claktory {

// The longest link taken, as the app's own (lib/links.dart's
// linkMaxLength): anything longer is dropped unread.
constexpr std::size_t kLinkMaxLength = 4096;

// Whether [argument] is a link the app opens: one of its schemes
// (claktory, claktory-dev, claktory-debug, factory; any case) and a colon,
// then printable ASCII only, as a browser hands a link over (anything else
// percent-encoded), and no longer than kLinkMaxLength.
bool IsAppLink(const std::string& argument);

// The links among a start's arguments, in order: what the scheme's open
// command, or a second start, passes on.
std::vector<std::string> AppLinks(const std::vector<std::string>& arguments);

// The arguments that aren't links, for the app's own use; none at all when
// any is a link. A start from a link carries nothing else, and Windows puts
// the link into the open command as it was given, so a link that isn't
// percent-encoded (`claktory:x" --flag "`) may run on into arguments of
// its own.
std::vector<std::string> NonLinkArguments(
    const std::vector<std::string>& arguments);

}  // namespace claktory

#endif  // RUNNER_CORE_LINKS_H_
