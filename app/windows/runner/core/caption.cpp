#include "core/caption.h"

namespace claktory {

namespace {

bool Contains(const Rect& rect, int x, int y) {
  return x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom;
}

}  // namespace

CaptionHit HitInClient(int x, int y, int width, int top_edge,
                       const std::optional<CaptionButtons>& buttons) {
  if (buttons) {
    if (Contains(buttons->close, x, y)) return CaptionHit::kClose;
    if (Contains(buttons->maximize, x, y)) return CaptionHit::kMaximize;
    if (Contains(buttons->minimize, x, y)) return CaptionHit::kMinimize;
  }
  if (y < 0 || y >= top_edge) return CaptionHit::kClient;
  if (x < top_edge) return CaptionHit::kTopLeft;
  if (x >= width - top_edge) return CaptionHit::kTopRight;
  return CaptionHit::kTop;
}

std::optional<CaptionButton> ButtonOf(CaptionHit hit) {
  switch (hit) {
    case CaptionHit::kMinimize:
      return CaptionButton::kMinimize;
    case CaptionHit::kMaximize:
      return CaptionButton::kMaximize;
    case CaptionHit::kClose:
      return CaptionButton::kClose;
    default:
      return std::nullopt;
  }
}

bool CaptionPointer::Move(std::optional<CaptionButton> over) {
  if (over == hovered_) return false;
  hovered_ = over;
  return true;
}

bool CaptionPointer::Leave() {
  bool changed = hovered_.has_value() || pressed_.has_value();
  hovered_.reset();
  pressed_.reset();
  return changed;
}

bool CaptionPointer::Press(std::optional<CaptionButton> over) {
  hovered_ = over;
  if (over == pressed_) return false;
  pressed_ = over;
  return true;
}

std::optional<CaptionButton> CaptionPointer::Release(
    std::optional<CaptionButton> over) {
  std::optional<CaptionButton> went_down = pressed_;
  pressed_.reset();
  hovered_ = over;
  if (went_down && went_down == over) return over;
  return std::nullopt;
}

}  // namespace claktory
