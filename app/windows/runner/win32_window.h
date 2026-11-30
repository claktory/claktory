#ifndef RUNNER_WIN32_WINDOW_H_
#define RUNNER_WIN32_WINDOW_H_

#include <windows.h>

#include <functional>
#include <memory>
#include <optional>
#include <string>

#include "core/caption.h"

// A class abstraction for a high DPI-aware Win32 Window. Intended to be
// inherited from by classes that wish to specialize with custom
// rendering and input handling
class Win32Window {
 public:
  Win32Window();
  virtual ~Win32Window();

  // Creates a win32 window with |title| at |frame|, in physical pixels
  // (window_placement.h works it out), to be shown maximized if |maximized|.
  // The window is invisible until |Show| is called. Returns true if the window
  // was created successfully.
  bool Create(const std::wstring& title, const RECT& frame, bool maximized);

  // Show the current window, maximized if it was left so. Returns true if the
  // window was successfully shown.
  bool Show();

  // Release OS resources associated with window.
  void Destroy();

  // Inserts |content| into the window tree.
  void SetChildContent(HWND content);

  // Returns the backing Window handle to enable clients to set icon and other
  // window properties. Returns nullptr if the window has been destroyed.
  HWND GetHandle();

  // If true, closing this window will quit the application.
  void SetQuitOnClose(bool quit_on_close);

  // Return a RECT representing the bounds of the current client area.
  RECT GetClientArea();

  // Whether the title bar is drawn into the window (title_bar.h).
  bool integrated() const { return integrated_; }

  // Where the app drew its caption buttons, in the client area's physical
  // pixels; none to stop answering for them.
  void SetCaptionButtons(std::optional<claktory::CaptionButtons> buttons);

  // Acts as the caption [button] clicked: also how the app's own buttons
  // act when pressed another way (a screen reader, the keyboard).
  void PressCaptionButton(claktory::CaptionButton button);

  bool maximized();

  // Whether the window is the one in front, as Windows last said.
  bool active() const { return active_; }

  // Opens Windows' window menu (Restore, Move, Size, Minimize, Maximize,
  // Close) at [screen], and does what's chosen.
  void ShowSystemMenu(POINT screen);

  // The caption button the pointer is over, and the one it's pressing.
  std::optional<claktory::CaptionButton> hovered_caption_button() const {
    return caption_pointer_.hovered();
  }
  std::optional<claktory::CaptionButton> pressed_caption_button() const {
    return caption_pointer_.pressed();
  }

 protected:
  // Processes and route salient window messages for mouse handling,
  // size change and DPI. Delegates handling of these to member overloads that
  // inheriting classes can handle.
  virtual LRESULT MessageHandler(HWND window,
                                 UINT const message,
                                 WPARAM const wparam,
                                 LPARAM const lparam) noexcept;

  // Called when CreateAndShow is called, allowing subclass window-related
  // setup. Subclasses should return false if setup fails.
  virtual bool OnCreate();

  // Called when Destroy is called.
  virtual void OnDestroy();

  // Called when what the caption buttons show changed: hovered, pressed, or
  // the window maximized or restored.
  virtual void OnCaptionChanged() {}

 private:
  friend class WindowClassRegistrar;

  // OS callback called by message pump. Handles the WM_NCCREATE message which
  // is passed when the non-client area is being created and enables automatic
  // non-client DPI scaling so that the non-client area automatically
  // responds to changes in DPI. All other messages are handled by
  // MessageHandler.
  static LRESULT CALLBACK WndProc(HWND const window,
                                  UINT const message,
                                  WPARAM const wparam,
                                  LPARAM const lparam) noexcept;

  // Retrieves a class instance pointer for |window|
  static Win32Window* GetThisFromHandle(HWND const window) noexcept;

  // Update the window frame's theme to match the system theme: dark or light
  // title bar, in the app's own sidebar, text and hairline colors
  // (docs/IDENTITY.md) where Windows 11 lets an app color it.
  static void UpdateTheme(HWND const window);

  bool quit_on_close_ = false;

  // Whether |Show| shows it maximized: it was left so last time.
  bool show_maximized_ = false;

  // Between WM_ENTERSIZEMOVE and WM_EXITSIZEMOVE: the person is moving or
  // resizing it, and its place is kept once they stop.
  bool in_size_move_ = false;

  // window handle for top level window.
  HWND window_handle_ = nullptr;

  // window handle for hosted content.
  HWND child_content_ = nullptr;

  // The title bar is drawn into the window (title_bar.h).
  bool integrated_ = false;

  std::optional<claktory::CaptionButtons> caption_buttons_;
  claktory::CaptionPointer caption_pointer_;

  // Asked to hear when the pointer leaves the non-client area.
  bool tracking_caption_ = false;

  bool active_ = true;

  // What a point on the screen is, with the title bar drawn in.
  claktory::CaptionHit CaptionHitAt(POINT screen);

  // The Flutter view's window procedure, with the title bar drawn in.
  static LRESULT CALLBACK ViewProc(HWND view, UINT message, WPARAM wparam,
                                   LPARAM lparam);
};

#endif  // RUNNER_WIN32_WINDOW_H_
