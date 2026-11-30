#ifndef RUNNER_TITLE_BAR_H_
#define RUNNER_TITLE_BAR_H_

#include <windows.h>

#include "core/caption.h"

// The title bar drawn into the window (docs/IDENTITY.md: no empty band above
// the header bars). Windows' own title bar goes; the app's band takes its
// place at the very top, with the caption buttons the app draws at its right
// (lib's window controls tell where, over factory/window). The window
// answers Windows for them as for its own (HTMINBUTTON, HTMAXBUTTON,
// HTCLOSE), so Snap Layouts opens from Maximize, and tells the app which one
// the pointer is over or pressing, to draw it so (core/caption.h). The top
// edge still resizes it.
//
// Always, unless CLAKTORY_TITLE_BAR=system asks for Windows' own title bar.
namespace title_bar {

// Whether this start draws the title bar into the window.
bool Wanted();

// How far [window]'s top edge resizes it from inside its client area, in
// physical pixels: nothing while it's maximized.
int TopEdge(HWND window);

// What WM_NCCALCSIZE makes the client area: everything but the side and
// bottom edges Windows resizes by, from the very top; while maximized, from
// the screen's top, below the frame that hangs over it.
void FitClient(HWND window, NCCALCSIZE_PARAMS* params, RECT proposed);

// What WM_NCHITTEST answers for [hit].
LRESULT HitTestAnswer(claktory::CaptionHit hit);

// The caption button a non-client hit test answer ([wparam] of the
// WM_NC*MOUSE* messages) is, if any.
std::optional<claktory::CaptionButton> ButtonOfAnswer(WPARAM answer);

}  // namespace title_bar

#endif  // RUNNER_TITLE_BAR_H_
