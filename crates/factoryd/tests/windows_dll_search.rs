//! factoryd's DLL search on Windows (`windows::dll_search`): once limited, a
//! DLL in the folder it was started in is no longer looked for. A file of
//! its own: the search order and the current folder are the process's.
#![cfg(windows)]

use std::os::windows::ffi::OsStrExt as _;

use windows_sys::Win32::Foundation::{ERROR_BAD_EXE_FORMAT, ERROR_MOD_NOT_FOUND, FreeLibrary, GetLastError};
use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

/// Why loading `name` by name failed: the Windows error.
fn load_error(name: &str) -> u32 {
    let wide: Vec<u16> = std::ffi::OsStr::new(name).encode_wide().chain([0]).collect();
    // SAFETY: a NUL-terminated name; a module it loads is freed at once.
    unsafe {
        let module = LoadLibraryW(wide.as_ptr());
        if !module.is_null() {
            FreeLibrary(module);
            return 0;
        }
        GetLastError()
    }
}

#[test]
fn a_dll_in_the_folder_factoryd_started_in_is_never_loaded() {
    let dir = std::env::temp_dir().join(format!("factoryd-dll-search-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("claktory_dll_probe.dll"), b"not a DLL").unwrap();
    std::env::set_current_dir(&dir).unwrap();

    assert_eq!(load_error("claktory_dll_probe.dll"), ERROR_BAD_EXE_FORMAT, "Windows' own order finds it in the current folder");
    factoryd::windows::dll_search::limit().expect("limited");
    assert_eq!(load_error("claktory_dll_probe.dll"), ERROR_MOD_NOT_FOUND, "no longer looked for there");
    assert_eq!(load_error("version.dll"), 0, "System32's still load");

    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
