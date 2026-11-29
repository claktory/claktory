//! The daemon's registration with launchd, as the person: Claktory
//! Browser.app's own program asks ServiceManagement (`SMAppService`) to add
//! the daemon its bundle carries, which macOS then shows in System Settings
//! for the person to allow. factoryd runs `claktory-browser register`,
//! `status`, `unregister` or `open-settings` and reads the one JSON line it
//! prints: `{"status": …, "error": …}`.

use std::ffi::{CStr, c_char, c_void};
use std::process::ExitCode;

use serde::{Deserialize, Serialize};

use super::PLIST;

/// Where the daemon stands with launchd, as ServiceManagement says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Registration {
    NotRegistered,
    Enabled,
    /// Registered, waiting for the person to allow it in System Settings.
    RequiresApproval,
    /// The bundle carries no daemon by that name.
    NotFound,
}

impl Registration {
    fn of(status: isize) -> Registration {
        match status {
            1 => Registration::Enabled,
            2 => Registration::RequiresApproval,
            3 => Registration::NotFound,
            _ => Registration::NotRegistered,
        }
    }
}

/// What `claktory-browser register` and the others print, one line.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Answer {
    pub status: Option<Registration>,
    pub error: Option<String>,
}

pub(crate) fn main(verb: &str) -> ExitCode {
    let answer = match verb {
        "status" => service().map(|service| Answer { status: Some(service.status()), error: None }),
        "register" => service().map(|service| {
            let error = service.register().err();
            Answer { status: Some(service.status()), error }
        }),
        "unregister" => service().map(|service| {
            let error = service.unregister().err();
            Answer { status: Some(service.status()), error }
        }),
        "open-settings" => open_settings().map(|()| Answer { status: None, error: None }),
        _ => Err(format!("no such verb: {verb}")),
    };
    let answer = answer.unwrap_or_else(|error| Answer { status: None, error: Some(error) });
    let failed = answer.error.is_some() && answer.status != Some(Registration::RequiresApproval);
    println!("{}", serde_json::to_string(&answer).unwrap_or_default());
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// `+[SMAppService daemonServiceWithPlistName:]` for the daemon this bundle
/// carries.
struct Service(*const c_void);

fn service() -> Result<Service, String> {
    let class = class("SMAppService")?;
    let name = NsString::new(PLIST);
    // SAFETY: a class method taking an NSString (a CFString, toll-free
    // bridged) and returning an autoreleased object, null-checked; the
    // process ends before any pool would drain it.
    let service = unsafe {
        let send: extern "C" fn(*const c_void, *const c_void, *const c_void) -> *const c_void = std::mem::transmute(objc_msgSend as *const ());
        send(class, selector(c"daemonServiceWithPlistName:"), name.0)
    };
    if service.is_null() { Err("ServiceManagement made no service for the browser's daemon".to_owned()) } else { Ok(Service(service)) }
}

impl Service {
    fn status(&self) -> Registration {
        // SAFETY: `-status` takes nothing and returns an NSInteger.
        let status = unsafe {
            let send: extern "C" fn(*const c_void, *const c_void) -> isize = std::mem::transmute(objc_msgSend as *const ());
            send(self.0, selector(c"status"))
        };
        Registration::of(status)
    }

    fn register(&self) -> Result<(), String> {
        self.call(c"registerAndReturnError:")
    }

    fn unregister(&self) -> Result<(), String> {
        self.call(c"unregisterAndReturnError:")
    }

    /// A method taking `NSError **` and returning BOOL.
    fn call(&self, name: &CStr) -> Result<(), String> {
        let mut error: *const c_void = std::ptr::null();
        // SAFETY: the method's own signature; `error` is ours to be filled
        // with an autoreleased NSError or left null.
        let done = unsafe {
            let send: extern "C" fn(*const c_void, *const c_void, *mut *const c_void) -> u8 = std::mem::transmute(objc_msgSend as *const ());
            send(self.0, selector(name), &mut error)
        };
        if done != 0 { Ok(()) } else { Err(described(error)) }
    }
}

/// `+[SMAppService openSystemSettingsLoginItems]`: System Settings, at
/// Login Items, where the person allows the daemon.
fn open_settings() -> Result<(), String> {
    let class = class("SMAppService")?;
    // SAFETY: a class method taking and returning nothing.
    unsafe {
        let send: extern "C" fn(*const c_void, *const c_void) = std::mem::transmute(objc_msgSend as *const ());
        send(class, selector(c"openSystemSettingsLoginItems"));
    }
    Ok(())
}

/// An NSError's localized description and code, or a word for none.
fn described(error: *const c_void) -> String {
    if error.is_null() {
        return "ServiceManagement refused without saying why".to_owned();
    }
    // SAFETY: an NSError's `-code` (NSInteger) and `-localizedDescription`
    // (an NSString, a CFString, read into our own buffer).
    unsafe {
        let code: extern "C" fn(*const c_void, *const c_void) -> isize = std::mem::transmute(objc_msgSend as *const ());
        let code = code(error, selector(c"code"));
        let text: extern "C" fn(*const c_void, *const c_void) -> *const c_void = std::mem::transmute(objc_msgSend as *const ());
        let text = text(error, selector(c"localizedDescription"));
        let mut buffer = vec![0 as c_char; 1024];
        if text.is_null() || CFStringGetCString(text, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) == 0 {
            return format!("ServiceManagement refused ({code})");
        }
        format!("{} ({code})", CStr::from_ptr(buffer.as_ptr()).to_string_lossy())
    }
}

fn class(name: &str) -> Result<*const c_void, String> {
    let text = std::ffi::CString::new(name).map_err(|error| error.to_string())?;
    // SAFETY: a C string that outlives the call.
    let class = unsafe { objc_getClass(text.as_ptr()) };
    if class.is_null() { Err(format!("this Mac has no {name}: Claktory's browser needs macOS 13 or later")) } else { Ok(class) }
}

fn selector(name: &CStr) -> *const c_void {
    // SAFETY: a C string that outlives the call; selectors live forever.
    unsafe { sel_registerName(name.as_ptr()) }
}

/// A CFString of ours (an NSString to Objective-C), released when dropped.
struct NsString(*const c_void);

impl NsString {
    fn new(text: &str) -> NsString {
        // SAFETY: bytes that live across the call; the string made is ours.
        NsString(unsafe { CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), text.len() as isize, UTF8, 0) })
    }
}

impl Drop for NsString {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the string we made, released once.
            unsafe { CFRelease(self.0) };
        }
    }
}

const UTF8: u32 = 0x0800_0100;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *const c_void;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
}

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(allocator: *const c_void, bytes: *const u8, length: isize, encoding: u32, external: u8) -> *const c_void;
    fn CFStringGetCString(string: *const c_void, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFRelease(object: *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run from a program outside any bundle, ServiceManagement finds no
    /// daemon to register: the answer says so rather than claiming it's on.
    #[test]
    fn outside_its_bundle_the_daemon_is_not_found() {
        let service = service().expect("macOS 13 or later has SMAppService");
        assert_ne!(service.status(), Registration::Enabled);
    }
}
