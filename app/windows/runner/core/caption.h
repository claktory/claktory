#ifndef RUNNER_CORE_CAPTION_H_
#define RUNNER_CORE_CAPTION_H_

// The title bar drawn into the window (title_bar.h): what a point in the
// window's client area is, and the caption buttons' hover and press, which
// the app draws and Windows tracks as its own (so Snap Layouts opens from
// Maximize). In the client area's physical pixels. Standard C++17 only, so
// the tests build it anywhere.

#include <optional>

#include "core/window_geometry.h"

namespace claktory {

enum class CaptionButton { kMinimize, kMaximize, kClose };

// Where the app drew its caption buttons; none until it says.
struct CaptionButtons {
  Rect minimize;
  Rect maximize;
  Rect close;
};

enum class CaptionHit {
  kClient,
  kTop,
  kTopLeft,
  kTopRight,
  kMinimize,
  kMaximize,
  kClose,
};

// What the point [x], [y] of a client area [width] wide is: a caption
// button, then the top edge, [top_edge] deep (none while maximized), that
// resizes the window, else the app's own.
CaptionHit HitInClient(int x, int y, int width, int top_edge,
                       const std::optional<CaptionButtons>& buttons);

// The caption button [hit] is, if any.
std::optional<CaptionButton> ButtonOf(CaptionHit hit);

// The pointer over the caption buttons, as Windows reports it in the
// non-client area: which one it's over, and which one the button went down
// on. A button acts only when released over the one it went down on.
class CaptionPointer {
 public:
  std::optional<CaptionButton> hovered() const { return hovered_; }
  std::optional<CaptionButton> pressed() const { return pressed_; }

  // The pointer moved, over [over]. True when that changed what shows.
  bool Move(std::optional<CaptionButton> over);

  // The pointer left the buttons (or the window). True when that changed
  // what shows.
  bool Leave();

  // The button went down over [over].
  bool Press(std::optional<CaptionButton> over);

  // The button came up over [over]: the button to act on, if it went down
  // on that one.
  std::optional<CaptionButton> Release(std::optional<CaptionButton> over);

 private:
  std::optional<CaptionButton> hovered_;
  std::optional<CaptionButton> pressed_;
};

}  // namespace claktory

#endif  // RUNNER_CORE_CAPTION_H_
