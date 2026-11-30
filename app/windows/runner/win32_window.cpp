#include "win32_window.h"

#include <dwmapi.h>
#include <windowsx.h>
#include <cwchar>
#include <optional>
#include <flutter_windows.h>

#include "flavor.h"
#include "resource.h"
#include "title_bar.h"
#include "utils.h"
#include "window_placement.h"

namespace {

/// Window attribute that enables dark mode window decorations.
///
/// Redefined in case the developer's machine has a Windows SDK older than
/// version 10.0.22000.0.
/// See: https://docs.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute
#ifndef DWMWA_USE_IMMERSIVE_DARK_MODE
#define DWMWA_USE_IMMERSIVE_DARK_MODE 20
#endif
// Windows 11's title bar and border colors, likewise.
#ifndef DWMWA_BORDER_COLOR
#define DWMWA_BORDER_COLOR 34
#endif
#ifndef DWMWA_CAPTION_COLOR
#define DWMWA_CAPTION_COLOR 35
#endif
#ifndef DWMWA_TEXT_COLOR
#define DWMWA_TEXT_COLOR 36
#endif

// The app's own id (flavor.h), so Claktory's and Claktory Dev's windows are
// never taken for each other's.
constexpr const wchar_t* kWindowClassName = flavor::kAppId;

// docs/IDENTITY.md's sidebar, text and hairline, dark and light, as COLORREFs.
constexpr COLORREF kDarkCaption = RGB(0x15, 0x15, 0x17);
constexpr COLORREF kDarkText = RGB(0xED, 0xED, 0xEF);
constexpr COLORREF kDarkBorder = RGB(0x23, 0x23, 0x27);
constexpr COLORREF kLightCaption = RGB(0xF5, 0xF5, 0xF6);
constexpr COLORREF kLightText = RGB(0x18, 0x18, 0x1B);
constexpr COLORREF kLightBorder = RGB(0xE4, 0xE4, 0xE7);

/// Registry key for app theme preference.
///
/// A value of 0 indicates apps should use dark mode. A non-zero or missing
/// value indicates apps should use light mode.
constexpr const wchar_t kGetPreferredBrightnessRegKey[] =
  L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
constexpr const wchar_t kGetPreferredBrightnessRegValue[] = L"AppsUseLightTheme";

// The number of Win32Window objects that currently exist.
static int g_active_window_count = 0;

using EnableNonClientDpiScaling = BOOL __stdcall(HWND hwnd);

// Dynamically loads the |EnableNonClientDpiScaling| from the User32 module.
// This API is only needed for PerMonitor V1 awareness mode.
void EnableFullDpiSupportIfAvailable(HWND hwnd) {
  HMODULE user32_module = LoadLibraryA("User32.dll");
  if (!user32_module) {
    return;
  }
  auto enable_non_client_dpi_scaling =
      reinterpret_cast<EnableNonClientDpiScaling*>(
          GetProcAddress(user32_module, "EnableNonClientDpiScaling"));
  if (enable_non_client_dpi_scaling != nullptr) {
    enable_non_client_dpi_scaling(hwnd);
  }
  FreeLibrary(user32_module);
}

// The view's own window procedure, before ViewProc took its place.
WNDPROC g_view_proc = nullptr;

}  // namespace

// Manages the Win32Window's window class registration.
class WindowClassRegistrar {
 public:
  ~WindowClassRegistrar() = default;

  // Returns the singleton registrar instance.
  static WindowClassRegistrar* GetInstance() {
    if (!instance_) {
      instance_ = new WindowClassRegistrar();
    }
    return instance_;
  }

  // Returns the name of the window class, registering the class if it hasn't
  // previously been registered.
  const wchar_t* GetWindowClass();

  // Unregisters the window class. Should only be called if there are no
  // instances of the window.
  void UnregisterWindowClass();

 private:
  WindowClassRegistrar() = default;

  static WindowClassRegistrar* instance_;

  bool class_registered_ = false;
};

WindowClassRegistrar* WindowClassRegistrar::instance_ = nullptr;

const wchar_t* WindowClassRegistrar::GetWindowClass() {
  if (!class_registered_) {
    WNDCLASS window_class{};
    window_class.hCursor = LoadCursor(nullptr, IDC_ARROW);
    window_class.lpszClassName = kWindowClassName;
    window_class.style = CS_HREDRAW | CS_VREDRAW;
    window_class.cbClsExtra = 0;
    window_class.cbWndExtra = 0;
    window_class.hInstance = GetModuleHandle(nullptr);
    window_class.hIcon =
        LoadIcon(window_class.hInstance, MAKEINTRESOURCE(IDI_APP_ICON));
    window_class.hbrBackground = 0;
    window_class.lpszMenuName = nullptr;
    window_class.lpfnWndProc = Win32Window::WndProc;
    RegisterClass(&window_class);
    class_registered_ = true;
  }
  return kWindowClassName;
}

void WindowClassRegistrar::UnregisterWindowClass() {
  UnregisterClass(kWindowClassName, nullptr);
  class_registered_ = false;
}

Win32Window::Win32Window() {
  ++g_active_window_count;
}

Win32Window::~Win32Window() {
  --g_active_window_count;
  Destroy();
}

bool Win32Window::Create(const std::wstring& title,
                         const RECT& frame,
                         bool maximized) {
  Destroy();

  const wchar_t* window_class =
      WindowClassRegistrar::GetInstance()->GetWindowClass();

  show_maximized_ = maximized;
  HWND window = CreateWindow(
      window_class, title.c_str(), WS_OVERLAPPEDWINDOW, frame.left, frame.top,
      frame.right - frame.left, frame.bottom - frame.top, nullptr, nullptr,
      GetModuleHandle(nullptr), this);

  if (!window) {
    return false;
  }

  UpdateTheme(window);
  integrated_ = title_bar::Wanted();
  if (integrated_) {
    // Its client area worked out again, without Windows' own title bar.
    SetWindowPos(window, nullptr, 0, 0, 0, 0,
                 SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER |
                     SWP_NOACTIVATE);
  }

  return OnCreate();
}

bool Win32Window::Show() {
  return ShowWindow(window_handle_,
                    show_maximized_ ? SW_SHOWMAXIMIZED : SW_SHOWNORMAL);
}

// static
LRESULT CALLBACK Win32Window::WndProc(HWND const window,
                                      UINT const message,
                                      WPARAM const wparam,
                                      LPARAM const lparam) noexcept {
  if (message == WM_NCCREATE) {
    auto window_struct = reinterpret_cast<CREATESTRUCT*>(lparam);
    SetWindowLongPtr(window, GWLP_USERDATA,
                     reinterpret_cast<LONG_PTR>(window_struct->lpCreateParams));

    auto that = static_cast<Win32Window*>(window_struct->lpCreateParams);
    EnableFullDpiSupportIfAvailable(window);
    that->window_handle_ = window;
  } else if (Win32Window* that = GetThisFromHandle(window)) {
    return that->MessageHandler(window, message, wparam, lparam);
  }

  return DefWindowProc(window, message, wparam, lparam);
}

LRESULT
Win32Window::MessageHandler(HWND hwnd,
                            UINT const message,
                            WPARAM const wparam,
                            LPARAM const lparam) noexcept {
  if (integrated_) {
    switch (message) {
      case WM_NCCALCSIZE:
        if (wparam) {
          auto params = reinterpret_cast<NCCALCSIZE_PARAMS*>(lparam);
          RECT proposed = params->rgrc[0];
          DefWindowProc(hwnd, message, wparam, lparam);
          title_bar::FitClient(hwnd, params, proposed);
          return 0;
        }
        break;
      case WM_NCHITTEST: {
        LRESULT hit = DefWindowProc(hwnd, message, wparam, lparam);
        if (hit != HTCLIENT) return hit;
        return title_bar::HitTestAnswer(
            CaptionHitAt(POINT{GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)}));
      }
      // The caption buttons are the app's to draw, so Windows doesn't draw
      // its own over them: their hover, press and click are kept here and
      // told to the app.
      case WM_NCMOUSEMOVE: {
        auto over = title_bar::ButtonOfAnswer(wparam);
        if (!tracking_caption_) {
          TRACKMOUSEEVENT track{sizeof(TRACKMOUSEEVENT),
                                TME_LEAVE | TME_NONCLIENT, hwnd, 0};
          tracking_caption_ = TrackMouseEvent(&track) != FALSE;
        }
        if (caption_pointer_.Move(over)) OnCaptionChanged();
        // Windows' own handling goes on: Snap Layouts opens from it.
        break;
      }
      case WM_NCMOUSELEAVE:
        tracking_caption_ = false;
        if (caption_pointer_.Leave()) OnCaptionChanged();
        break;
      case WM_NCLBUTTONDOWN:
      case WM_NCLBUTTONDBLCLK:
        if (auto over = title_bar::ButtonOfAnswer(wparam)) {
          if (caption_pointer_.Press(over)) OnCaptionChanged();
          return 0;
        }
        break;
      case WM_NCLBUTTONUP:
        if (auto over = title_bar::ButtonOfAnswer(wparam)) {
          std::optional<claktory::CaptionButton> act =
              caption_pointer_.Release(over);
          OnCaptionChanged();
          if (act) PressCaptionButton(*act);
          return 0;
        }
        break;
      case WM_NCRBUTTONDOWN:
      case WM_NCRBUTTONUP:
        if (title_bar::ButtonOfAnswer(wparam)) return 0;
        break;
      // Windows' own keyboard menu would leave the window in its menu mode
      // after Esc, with no title bar to show it: keys go to a menu no one
      // sees, and Minimize and Close asked for meanwhile are dropped. Alt+Space
      // opens the same menu the band's right-click does, which Esc closes
      // fully; Alt or F10 alone has no menu bar to go to.
      case WM_SYSCOMMAND:
        if ((wparam & 0xFFF0) == SC_KEYMENU) {
          if (lparam == ' ') {
            Log("window menu asked for from the keyboard");
            RECT frame{};
            ::GetWindowRect(hwnd, &frame);
            UINT dpi = ::GetDpiForWindow(hwnd);
            ShowSystemMenu(POINT{
                frame.left + ::GetSystemMetricsForDpi(SM_CXFRAME, dpi),
                frame.top + ::GetSystemMetricsForDpi(SM_CYCAPTION, dpi)});
            return 0;
          }
          if (lparam == 0) return 0;
        }
        break;
    }
  }
  switch (message) {
    case WM_DESTROY:
      SaveWindowPlacement(hwnd);
      window_handle_ = nullptr;
      Destroy();
      if (quit_on_close_) {
        PostQuitMessage(0);
      }
      return 0;

    case WM_DPICHANGED: {
      auto newRectSize = reinterpret_cast<RECT*>(lparam);
      LONG newWidth = newRectSize->right - newRectSize->left;
      LONG newHeight = newRectSize->bottom - newRectSize->top;

      SetWindowPos(hwnd, nullptr, newRectSize->left, newRectSize->top, newWidth,
                   newHeight, SWP_NOZORDER | SWP_NOACTIVATE);

      return 0;
    }
    case WM_GETMINMAXINFO: {
      // At least 800 x 500 (docs/IDENTITY.md), at this screen's scale.
      auto info = reinterpret_cast<MINMAXINFO*>(lparam);
      info->ptMinTrackSize = MinimumWindowSize(FlutterDesktopGetDpiForMonitor(
          MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)));
      return 0;
    }

    case WM_ENTERSIZEMOVE:
      in_size_move_ = true;
      break;

    case WM_EXITSIZEMOVE:
      // Moved or resized by the person: kept for next time, as the Mac's
      // frame autosave does.
      in_size_move_ = false;
      SaveWindowPlacement(hwnd);
      break;

    case WM_QUERYENDSESSION:
      // Signing out or shutting down may end the app without WM_DESTROY.
      SaveWindowPlacement(hwnd);
      break;

    case WM_SETTINGCHANGE:
      // The person switched Windows between dark and light.
      if (lparam != 0 &&
          wcscmp(reinterpret_cast<const wchar_t*>(lparam),
                 L"ImmersiveColorSet") == 0) {
        UpdateTheme(hwnd);
      }
      break;

    case WM_SIZE: {
      if (!in_size_move_ && IsWindowVisible(hwnd) &&
          (wparam == SIZE_MAXIMIZED || wparam == SIZE_RESTORED)) {
        // Maximized or restored (by the buttons, a double-click, Snap); a
        // resize by the edges is kept once it ends (WM_EXITSIZEMOVE).
        SaveWindowPlacement(hwnd);
      }
      RECT rect = GetClientArea();
      if (child_content_ != nullptr) {
        // Size and position the child window.
        MoveWindow(child_content_, rect.left, rect.top, rect.right - rect.left,
                   rect.bottom - rect.top, TRUE);
      }
      // Maximize shows as Restore, and back.
      if (integrated_) OnCaptionChanged();
      return 0;
    }

    case WM_ACTIVATE:
      active_ = LOWORD(wparam) != WA_INACTIVE;
      // The caption buttons dim while another window is in front.
      if (integrated_) OnCaptionChanged();
      if (child_content_ != nullptr) {
        SetFocus(child_content_);
      }
      return 0;

    case WM_DWMCOLORIZATIONCOLORCHANGED:
      UpdateTheme(hwnd);
      return 0;
  }

  return DefWindowProc(window_handle_, message, wparam, lparam);
}

void Win32Window::Destroy() {
  OnDestroy();

  if (window_handle_) {
    DestroyWindow(window_handle_);
    window_handle_ = nullptr;
  }
  if (g_active_window_count == 0) {
    WindowClassRegistrar::GetInstance()->UnregisterWindowClass();
  }
}

Win32Window* Win32Window::GetThisFromHandle(HWND const window) noexcept {
  return reinterpret_cast<Win32Window*>(
      GetWindowLongPtr(window, GWLP_USERDATA));
}

void Win32Window::SetChildContent(HWND content) {
  child_content_ = content;
  SetParent(content, window_handle_);
  RECT frame = GetClientArea();

  MoveWindow(content, frame.left, frame.top, frame.right - frame.left,
             frame.bottom - frame.top, true);
  if (integrated_) {
    g_view_proc = reinterpret_cast<WNDPROC>(SetWindowLongPtr(
        content, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(ViewProc)));
  }

  SetFocus(child_content_);
}

// static
LRESULT CALLBACK Win32Window::ViewProc(HWND view, UINT message, WPARAM wparam,
                                       LPARAM lparam) {
  // With the title bar drawn in, the view lets the top edge and the caption
  // buttons through to the window, which answers Windows for them.
  if (message == WM_NCHITTEST) {
    Win32Window* that = GetThisFromHandle(::GetParent(view));
    if (that != nullptr &&
        that->CaptionHitAt(POINT{GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)}) !=
            claktory::CaptionHit::kClient) {
      return HTTRANSPARENT;
    }
  }
  return ::CallWindowProc(g_view_proc, view, message, wparam, lparam);
}

claktory::CaptionHit Win32Window::CaptionHitAt(POINT screen) {
  ::ScreenToClient(window_handle_, &screen);
  RECT client = GetClientArea();
  return claktory::HitInClient(screen.x, screen.y, client.right - client.left,
                               title_bar::TopEdge(window_handle_),
                               caption_buttons_);
}

void Win32Window::SetCaptionButtons(
    std::optional<claktory::CaptionButtons> buttons) {
  caption_buttons_ = buttons;
}

bool Win32Window::maximized() { return IsZoomed(window_handle_) != FALSE; }

void Win32Window::ShowSystemMenu(POINT screen) {
  HMENU menu = GetSystemMenu(window_handle_, FALSE);
  if (menu == nullptr) return;
  // As Windows sets it for its own title bar: what the window can do now.
  bool zoomed = maximized();
  auto enable = [menu](UINT command, bool on) {
    EnableMenuItem(menu, command, MF_BYCOMMAND | (on ? MF_ENABLED : MF_GRAYED));
  };
  enable(SC_RESTORE, zoomed);
  enable(SC_MOVE, !zoomed);
  enable(SC_SIZE, !zoomed);
  enable(SC_MINIMIZE, true);
  enable(SC_MAXIMIZE, !zoomed);
  enable(SC_CLOSE, true);
  SetMenuDefaultItem(menu, zoomed ? SC_RESTORE : SC_MAXIMIZE, FALSE);
  UINT chosen = static_cast<UINT>(TrackPopupMenu(
      menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, screen.x, screen.y,
      0, window_handle_, nullptr));
  if (chosen != 0) {
    PostMessage(window_handle_, WM_SYSCOMMAND, chosen, 0);
  }
}

void Win32Window::PressCaptionButton(claktory::CaptionButton button) {
  switch (button) {
    case claktory::CaptionButton::kMinimize:
      PostMessage(window_handle_, WM_SYSCOMMAND, SC_MINIMIZE, 0);
      break;
    case claktory::CaptionButton::kMaximize:
      PostMessage(window_handle_, WM_SYSCOMMAND,
                  maximized() ? SC_RESTORE : SC_MAXIMIZE, 0);
      break;
    case claktory::CaptionButton::kClose:
      PostMessage(window_handle_, WM_SYSCOMMAND, SC_CLOSE, 0);
      break;
  }
}

RECT Win32Window::GetClientArea() {
  RECT frame;
  GetClientRect(window_handle_, &frame);
  return frame;
}

HWND Win32Window::GetHandle() {
  return window_handle_;
}

void Win32Window::SetQuitOnClose(bool quit_on_close) {
  quit_on_close_ = quit_on_close;
}

bool Win32Window::OnCreate() {
  // No-op; provided for subclasses.
  return true;
}

void Win32Window::OnDestroy() {
  // No-op; provided for subclasses.
}

void Win32Window::UpdateTheme(HWND const window) {
  DWORD light_mode;
  DWORD light_mode_size = sizeof(light_mode);
  LSTATUS result = RegGetValue(HKEY_CURRENT_USER, kGetPreferredBrightnessRegKey,
                               kGetPreferredBrightnessRegValue,
                               RRF_RT_REG_DWORD, nullptr, &light_mode,
                               &light_mode_size);

  // Light unless Windows says dark, as the template's runner does.
  BOOL enable_dark_mode = result == ERROR_SUCCESS && light_mode == 0;
  DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE,
                        &enable_dark_mode, sizeof(enable_dark_mode));
  // Windows 10 doesn't know these and refuses them, leaving its own colors.
  COLORREF caption = enable_dark_mode ? kDarkCaption : kLightCaption;
  COLORREF text = enable_dark_mode ? kDarkText : kLightText;
  COLORREF border = enable_dark_mode ? kDarkBorder : kLightBorder;
  DwmSetWindowAttribute(window, DWMWA_CAPTION_COLOR, &caption, sizeof(caption));
  DwmSetWindowAttribute(window, DWMWA_TEXT_COLOR, &text, sizeof(text));
  DwmSetWindowAttribute(window, DWMWA_BORDER_COLOR, &border, sizeof(border));
}
