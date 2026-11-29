#ifndef RUNNER_CORE_MEDIA_H_
#define RUNNER_CORE_MEDIA_H_

#include <string>

namespace claktory {

// Whether [path] (UTF-8) may be handed to Windows to open in the person's
// default player: a video the app can't play itself. Only a full path on a
// local drive ("C:\..." or "C:/..."), never a share or device path
// ("\\server\...", "\\?\..."), with no control characters, no colon past
// the drive's (an alternate data stream: "notes.exe:clip.mp4"), and a
// video's extension (mp4, m4v, mov; any case) as its last part. Opening
// anything else could run a program.
bool IsVideoToOpen(const std::string& path);

}  // namespace claktory

#endif  // RUNNER_CORE_MEDIA_H_
