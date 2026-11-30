#ifndef RUNNER_SECRET_CLIPBOARD_H_
#define RUNNER_SECRET_CLIPBOARD_H_

#include <windows.h>

#include <cstdint>
#include <optional>
#include <string>

// The clipboard for a code that unlocks something (lib/people/
// secret_clipboard.dart): a new device's code, a pipe invite's, recovery
// codes. A copy is plain text that Windows keeps out of the clipboard's
// history (Win+V), out of the cloud clipboard that would carry it to the
// person's other devices through their Microsoft account, and away from
// clipboard monitors that honour the exclusion, with this app's own mark
// saying when it stops working, so a later start can clear one left behind.
// Windows has no expiry of its own: the app clears it when it's due.
//
// [owner] is the window the clipboard is opened with; Windows needs one for
// a copy to stick.
namespace secret_clipboard {

// Copies [text] (UTF-8), working for [seconds] from now; its token, a
// random number kept in the copy's own mark that names it for Clear, or
// nullopt with [error] saying why it isn't copied.
std::optional<int64_t> Copy(HWND owner, const std::string& text,
                            int64_t seconds, std::string* error);

// Empties the clipboard if it still holds the copy [token] names, nothing if
// anything was copied since.
void Clear(HWND owner, int64_t token);

// Empties the clipboard if it holds one of this app's copies past its time.
// Reads only the mark, never the text.
void Sweep(HWND owner);

}  // namespace secret_clipboard

#endif  // RUNNER_SECRET_CLIPBOARD_H_
