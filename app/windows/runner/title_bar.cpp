#include "title_bar.h"

#include <cwchar>
#include <iterator>

namespace title_bar {
namespace {

int Edge(HWND window) {
  UINT dpi = ::GetDpiForWindow(window);
  return ::GetSystemMetricsForDpi(SM_CYFRAME, dpi) +
         ::GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
}

}  // namespace

bool Wanted() {
  wchar_t said[16] = {};
  DWORD length = ::GetEnvironmentVariableW(L"CLAKTORY_TITLE_BAR", said,
                                           static_cast<DWORD>(std::size(said)));
  return !(length > 0 && length < std::size(said) &&
           std::wcscmp(said, L"system") == 0);
}

int TopEdge(HWND window) { return ::IsZoomed(window) ? 0 : Edge(window); }

void FitClient(HWND window, NCCALCSIZE_PARAMS* params, RECT proposed) {
  params->rgrc[0].top = proposed.top + (::IsZoomed(window) ? Edge(window) : 0);
}

LRESULT HitTestAnswer(claktory::CaptionHit hit) {
  switch (hit) {
    case claktory::CaptionHit::kTop:
      return HTTOP;
    case claktory::CaptionHit::kTopLeft:
      return HTTOPLEFT;
    case claktory::CaptionHit::kTopRight:
      return HTTOPRIGHT;
    case claktory::CaptionHit::kMinimize:
      return HTMINBUTTON;
    case claktory::CaptionHit::kMaximize:
      return HTMAXBUTTON;
    case claktory::CaptionHit::kClose:
      return HTCLOSE;
    case claktory::CaptionHit::kClient:
      break;
  }
  return HTCLIENT;
}

std::optional<claktory::CaptionButton> ButtonOfAnswer(WPARAM answer) {
  switch (answer) {
    case HTMINBUTTON:
      return claktory::CaptionButton::kMinimize;
    case HTMAXBUTTON:
      return claktory::CaptionButton::kMaximize;
    case HTCLOSE:
      return claktory::CaptionButton::kClose;
    default:
      return std::nullopt;
  }
}

}  // namespace title_bar
