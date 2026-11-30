#ifndef RUNNER_LIBRARY_SEARCH_H_
#define RUNNER_LIBRARY_SEARCH_H_

#include <windows.h>

// From here on, a library loaded by name comes only from System32 or this
// exe's own folder, never the current folder or PATH, where anyone could
// leave one. The libraries the exe links come before this, from its own
// folder and System32 as Windows looks for them first; what loads later by
// name (the app's Rust library, Windows' own) is held to these two. A file
// looked for with SearchPath comes from the current folder only after
// Windows' own folders.
inline bool LimitLibrarySearch() {
  ::SetSearchPathMode(BASE_SEARCH_PATH_ENABLE_SAFE_SEARCHMODE |
                      BASE_SEARCH_PATH_PERMANENT);
  return ::SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 |
                                    LOAD_LIBRARY_SEARCH_APPLICATION_DIR) !=
         FALSE;
}

#endif  // RUNNER_LIBRARY_SEARCH_H_
