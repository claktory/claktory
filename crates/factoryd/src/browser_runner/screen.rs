//! The person's main display, for a headless Chrome on a Mac to show pages
//! as its screen (`--screen-info`), as a windowed Chrome shows them this
//! Mac's: its size, the work area under the menu bar and beside the Dock,
//! its scale, colour depth and gamut, read the way Chrome reads them
//! (Chromium's `ScreenMac`, from AppKit's `NSScreen`).
//!
//! The browser's runner can't read it: on a Mac it runs as a user with no
//! session on the screen. factoryd reads it, in a process of its own
//! (`factoryd browser-runner screen`), since AppKit is read on a process's
//! main thread and a fault in it ends only that process.

use std::ffi::{CStr, c_char, c_void};
use std::io::Read;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::wire::Screen;

/// How long the display read lasts before it's read again, and how long a
/// read may take: macOS checks a program it hasn't run before (a new
/// version's) for seconds at its first start.
const FRESH: Duration = Duration::from_secs(60);
const READING: Duration = Duration::from_secs(10);

/// The last read: what it gave (None when it gave nothing) and when.
static LAST: Mutex<Option<(Option<Screen>, Instant)>> = Mutex::new(None);

/// The main display, read by `program` (factoryd itself): the last read
/// while it's fresh, else read again. Only the first read is waited for;
/// after it, a stale one is used once while another is read beside it.
pub(crate) fn current(program: &Path) -> Option<Screen> {
    let last = *crate::locking::lock(&LAST);
    match last {
        Some((screen, at)) if at.elapsed() < FRESH => screen,
        Some((screen, _)) => {
            *crate::locking::lock(&LAST) = Some((screen, Instant::now()));
            let program = program.to_owned();
            std::thread::spawn(move || {
                let read = read(&program);
                *crate::locking::lock(&LAST) = Some((read, Instant::now()));
            });
            screen
        }
        None => {
            let read = read(program);
            *crate::locking::lock(&LAST) = Some((read, Instant::now()));
            read
        }
    }
}

/// Runs `program browser-runner screen` and reads what it says.
fn read(program: &Path) -> Option<Screen> {
    let mut child = Command::new(program)
        .args(["browser-runner", "screen"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let until = Instant::now() + READING;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut said = String::new();
    child.stdout.take()?.take(4096).read_to_string(&mut said).ok()?;
    serde_json::from_str::<Screen>(said.trim()).ok().filter(Screen::ok)
}

/// `factoryd browser-runner screen`: the main display, as one JSON line.
pub(crate) fn main() -> ExitCode {
    match main_display() {
        Some(screen) => {
            println!("{}", serde_json::to_string(&screen).unwrap_or_default());
            ExitCode::SUCCESS
        }
        None => ExitCode::FAILURE,
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// `NSDisplayGamutP3`.
const GAMUT_P3: isize = 2;

/// AppKit's first screen, the one with the menu bar, as Chromium makes its
/// display of it: the work area is the screen's visible frame, the depth
/// 30 bits when the screen can show more than SDR (but an Intel Mac's own
/// screen that shows at most twice SDR: Chrome leaves HDR off there).
fn main_display() -> Option<Screen> {
    // SAFETY: AppKit's path, a NUL-terminated string; the handle is kept
    // for the life of the process.
    let appkit = unsafe { libc::dlopen(c"/System/Library/Frameworks/AppKit.framework/AppKit".as_ptr(), libc::RTLD_LAZY) };
    if appkit.is_null() {
        return None;
    }
    // SAFETY: a class AppKit defines, looked up by its NUL-terminated name.
    let class = unsafe { objc_getClass(c"NSScreen".as_ptr()) };
    if class.is_null() {
        return None;
    }
    let screens = send_object(class, c"screens");
    let primary = if screens.is_null() { std::ptr::null() } else { send_object(screens, c"firstObject") };
    if primary.is_null() {
        return None;
    }
    let frame = send_rect(primary, c"frame");
    let visible = send_rect(primary, c"visibleFrame");
    let scale = send_double(primary, c"backingScaleFactor");
    let headroom = send_double(primary, c"maximumPotentialExtendedDynamicRangeColorComponentValue");
    let p3 = send_bool_with(primary, c"canRepresentDisplayGamut:", GAMUT_P3);
    // SAFETY: plain CoreGraphics calls on the main display's id.
    let internal = unsafe { CGDisplayIsBuiltin(CGMainDisplayID()) } != 0;
    let hdr = headroom > 1.0 && !(cfg!(target_arch = "x86_64") && internal && headroom <= 2.0);
    screen_of(frame, visible, scale, hdr, p3, internal)
}

/// The display Chrome makes of a screen's frame and visible frame (AppKit's
/// coordinates: from the bottom left, in points).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn screen_of(frame: Rect, visible: Rect, scale: f64, hdr: bool, p3: bool, internal: bool) -> Option<Screen> {
    let points = |value: f64| (value.is_finite() && (0.0..=f64::from(u16::MAX)).contains(&value.round())).then(|| value.round() as u16);
    let screen = Screen {
        width: points(frame.width)?,
        height: points(frame.height)?,
        scale: (scale.is_finite() && (1.0..=3.0).contains(&scale.round())).then(|| scale.round() as u8)?,
        work_top: points(frame.y + frame.height - visible.y - visible.height)?,
        work_left: points(visible.x - frame.x)?,
        work_bottom: points(visible.y - frame.y)?,
        work_right: points(frame.x + frame.width - visible.x - visible.width)?,
        color_depth: if hdr { 30 } else { 24 },
        p3,
        internal,
    };
    screen.ok().then_some(screen)
}

fn selector(name: &CStr) -> *const c_void {
    // SAFETY: a NUL-terminated selector name.
    unsafe { sel_registerName(name.as_ptr()) }
}

fn send_object(receiver: *const c_void, name: &CStr) -> *const c_void {
    // SAFETY: objc_msgSend called as the method's own signature: an object
    // returning an object.
    unsafe {
        let send: extern "C" fn(*const c_void, *const c_void) -> *const c_void = std::mem::transmute(objc_msgSend as *const ());
        send(receiver, selector(name))
    }
}

fn send_double(receiver: *const c_void, name: &CStr) -> f64 {
    // SAFETY: as `send_object`, for a method returning a CGFloat.
    unsafe {
        let send: extern "C" fn(*const c_void, *const c_void) -> f64 = std::mem::transmute(objc_msgSend as *const ());
        send(receiver, selector(name))
    }
}

fn send_bool_with(receiver: *const c_void, name: &CStr, argument: isize) -> bool {
    // SAFETY: as `send_object`, for a method taking an NSInteger and
    // returning a BOOL.
    unsafe {
        let send: extern "C" fn(*const c_void, *const c_void, isize) -> i8 = std::mem::transmute(objc_msgSend as *const ());
        send(receiver, selector(name), argument) != 0
    }
}

/// A method returning an NSRect: in registers on Apple silicon (four
/// doubles), through memory the caller gives on Intel (`_stret`).
fn send_rect(receiver: *const c_void, name: &CStr) -> Rect {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: as `send_object`, for a method returning an NSRect.
    unsafe {
        let send: extern "C" fn(*const c_void, *const c_void) -> Rect = std::mem::transmute(objc_msgSend as *const ());
        send(receiver, selector(name))
    }
    #[cfg(not(target_arch = "aarch64"))]
    // SAFETY: as `send_object`, the NSRect written where the first
    // argument points.
    unsafe {
        let mut rect = Rect::default();
        let send: extern "C" fn(*mut Rect, *const c_void, *const c_void) = std::mem::transmute(objc_msgSend_stret as *const ());
        send(&raw mut rect, receiver, selector(name));
        rect
    }
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *const c_void;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
    #[cfg(not(target_arch = "aarch64"))]
    fn objc_msgSend_stret();
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { x, y, width, height }
    }

    /// The work area is the screen less the menu bar above and the Dock
    /// below or beside it, as AppKit's bottom-left coordinates put them.
    #[test]
    fn the_work_area_is_what_the_menu_bar_and_dock_leave() {
        let ultrawide = screen_of(rect(0.0, 0.0, 3840.0, 1600.0), rect(0.0, 0.0, 3840.0, 1570.0), 1.0, false, true, false).expect("reads");
        assert_eq!((ultrawide.width, ultrawide.height, ultrawide.work_top, ultrawide.work_bottom), (3840, 1600, 30, 0));
        assert_eq!((ultrawide.color_depth, ultrawide.p3, ultrawide.internal), (24, true, false));
        let laptop = screen_of(rect(0.0, 0.0, 1512.0, 982.0), rect(0.0, 75.0, 1512.0, 870.0), 2.0, true, true, true).expect("reads");
        assert_eq!((laptop.scale, laptop.work_top, laptop.work_bottom, laptop.color_depth), (2, 37, 75, 30));
        let dock_left = screen_of(rect(0.0, 0.0, 1440.0, 900.0), rect(64.0, 0.0, 1376.0, 875.0), 2.0, false, false, true).expect("reads");
        assert_eq!((dock_left.work_left, dock_left.work_right, dock_left.work_top), (64, 0, 25));
        assert_eq!(dock_left.work_area(), (1376, 875));
    }

    #[test]
    fn a_screen_that_doesnt_read_as_a_macs_gives_none() {
        let whole = rect(0.0, 0.0, 1440.0, 900.0);
        assert!(screen_of(rect(0.0, 0.0, 0.0, 0.0), whole, 2.0, false, false, true).is_none());
        assert!(screen_of(whole, whole, 0.0, false, false, true).is_none());
        assert!(screen_of(whole, whole, f64::NAN, false, false, true).is_none());
        assert!(screen_of(whole, rect(0.0, 0.0, 1440.0, 100.0), 2.0, false, false, true).is_none(), "no room left to work in");
    }
}
