#ifndef RUNNER_VIDEO_OPENER_H_
#define RUNNER_VIDEO_OPENER_H_

#include <string>

// Whether the file at [path] (UTF-8) may go to the person's default player:
// a path claktory::IsVideoToOpen takes, naming a file that's there, and
// neither a folder nor a reparse point (a symlink to a .bat named
// clip.mp4: how the shell picks a verb for one varies by handler and
// version, and some resolve the target first).
bool IsVideoFileToOpen(const std::string& path);

// Opens the video at [path] in the person's default player, as a
// double-click in Explorer would, when IsVideoFileToOpen takes it. Whether
// Windows took it.
bool OpenVideoElsewhere(const std::string& path);

#endif  // RUNNER_VIDEO_OPENER_H_
